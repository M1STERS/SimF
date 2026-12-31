# Live runs

A **live run** (what **Play** starts) plays the schematic's transient as it goes, at
real time or slower, while its parts are worked with the pointer: a potentiometer
turned, a button pressed, a switch flipped. LEDs glow with their current, the [viewer](waveforms.md) follows the
newest points, and the Serial monitor talks to the microcontrollers. It is the same
simulation as a [batch run](gui-running.md) (Run for…, Advanced analysis…): the same
netlist, the same engine, the same models, only paced and open-ended.

## Starting, pausing, stopping

**Play** (F5, the orange button on the toolbar, or **Simulate → Play**) starts it. It
runs the schematic's `.tran`, or the default transient `.tran 0 1` when the command is
none or another analysis ([what Play runs](gui-running.md#play-run-for-and-advanced-analysis)).
The transient's stop time is the run's time scale (how much of the time the viewer
shows), not its end: a live run goes on until it is stopped. An analysis among the
directives, or a `.step`, is refused, with the reason in Messages. A netlist open as
text plays too (paced and streamed, with no parts to work), when it has one `.tran`
and no other analysis. While its programs are
built, the toolbar shows a bar with the program's name and the percentage done. The
percentage is cargo's own count for a Rust program. For a sketch SimF estimates it from the files
that arduino-cli has written: it never goes back, but it may jump or pause. With nothing to build
a turning circle says that the run is starting.

The run keeps to real time. Its simulated time does not pass the time since it
started (less the time it was paused) by more than one time step. A circuit too heavy
to keep up runs slower. When it can keep up again, it makes up at most the last quarter of
a second it lost, and goes on at real time from there. So a program that is busy for a moment
and then waits, as one that writes to a display and calls `delay()`, keeps to real time over
both, though its busy part may take longer. The toolbar shows how it goes:
`live: 1.23 s, 0.31× real time` (measured over the last second), `1.00× real time`
when it keeps up.

On a laptop on its adaptor, a Mega with an Uno, a Mega or an ESP32 with an LCD on I2C, and a keypad or a
sensor with a four-digit display all keep to real time, measured without a window to draw (see
[Performance](performance.md#real-time-phase-21)). On a slower or a busy computer a circuit may play slower;
what the parts do is the same.

**Pause** (F6) takes Play's place and holds the run; **Resume** (F6, or F5) goes on from
there. **Stop** (Esc), to its left, ends it; its points stay in the viewer. A run that fails (a circuit that stops
converging) ends with its points kept and its error in Messages, as a batch run's
would. The simulator's warnings are listed in Messages as they come: a start from
power-on (a circuit with no operating point, such as an astable 555), or what a part
warns of as it runs. (The netlist's own warnings, such as `ic=` without `uic`, are a
batch run's only.)

While a live run goes on, **the schematic is locked**: parts, wires and values
cannot be placed, moved, deleted or edited, and undo is off (the tools are greyed out,
in a narrow window they are only their icons, and in a narrower one rotate, mirror and
delete are away, to leave room for the run's buttons and its time).
The hint beside the drawer's tabs says what the pointer can do now: turn the circuit's
knobs, flip its switches, hold its buttons, plot a wire or a pin.
The parts list and the property pane leave their room to the sheet until Stop. What you
were typing in the property pane is entered first; if it is a name that cannot be used, the
run does not start. A part, a wire or a label still in hand is put down.
Selecting, panning (a middle or right drag), zooming, a
quick look (Alt+click) and the viewer work as usual. Probes cannot be placed, but those
on the sheet show the newest values, and a click on one plots it (see
[Probes](gui-running.md#probes)). Values set by the pointer during the run are not
written to the schematic: the next run starts from the schematic's values again.

## Working the parts

A component file says which of its parameters can be worked and how (`control`, in
[Writing components](components.md#parameters)); the window reads only that, never the
part's name. The shipped ones:

| Part | Control | With the pointer |
| --- | --- | --- |
| `potentiometer` (`position`) | knob | A click on it opens its **slider**, beside it: drag its handle, or click where it should go; ten times finer with Shift. Once the slider is clicked, the arrow keys turn it 1 % at a time, Home and End to its ends. Or the wheel, over the slider or the part: 1 % a notch (the wheel does not zoom there). |
| `push_button` (`pressed`) | press | Pressed while the left button is held on it; released when the button is let go or the pointer leaves it. |
| `toggle_switch`, `slide_switch` (`on`) | toggle | A click flips it. |
| `lm35` (`temp`) | knob | As the potentiometer: its temperature. |
| `dc_motor`, `servo`, `sg90` and the steppers (`load`) | knob | As the potentiometer: how hard the shaft is braked. |
| `lcd_16x2_i2c`, `lcd_20x4_i2c` (`contrast`) | knob | As the potentiometer: the trimmer on the back of the board. |
| `hc_sr04` (`distance`) | knob | As the potentiometer: how far the object is, in centimetres. |
| `dht11`, `dht22`, `bmp280`, `bme280`, `ds18b20`, `mpu6050` (not its temperature), `load_cell` (what each feels) | knob | As the potentiometer. Those with several have a field on the symbol for each: a click on the field opens its slider. |
| `ds1307`, `ds3231` (`date`, `clock`) | date, time | A click on the date or the time on the symbol opens a box. Its + and − step the year, the month and the day, or the hour, the minute and the second (hold one to go on); or type another (`2026-12-31`, `18:30:00` or `18:30`). Then click Set, press Enter or click elsewhere. What is no date or time is not taken: Set and Enter say so, and a click elsewhere drops it. Cancel and Escape leave it as it was. |
| `dip_switch_8` (`s1` to `s8`) | toggle | A click on one of its switches moves it. |
| `joystick` (`x` and `y`, `pressed`) | stick, press | Drag the stick on its round pad: it follows the pointer as far as the edge, and springs back to the middle when it is let go. Hold Shift while you let go, and it stays; a click on the pad frees it. The button beside it is pressed while the left button is held on it. |
| `rotary_encoder` (`left`, `right`, `pressed`) | press | A click on an arrow turns it one step, and holding it goes on turning. The knob is pressed while the left button is held on it. |
| `ir_receiver` (`up`, `ok`, `k1`...) | press | The keys of its remote control, beside it. |
| `pir_sensor` (`motion`) | press | Something moves before it while the left button is held. |
| `flame_sensor`, `sound_sensor`, `obstacle_sensor`, `line_sensor`, `soil_sensor` (what each feels, and its trimmer) | knob | As the potentiometer: a field for each. |
| `a4988` (`vref`) | knob | As the potentiometer: the trimmer of the coils' current. |
| `keypad_4x4`, `keypad_4x3` (`k11`...) | press | Each key is pressed while the left button is held on it. |
| `esp32c3_devkit` (`rst`, `boot`), `esp32_devkit_v1` (EN is `rst`, `boot`) | press | Each button is pressed while the left button is held on it, on the board's symbol: only there, so the pins beside them stay clear. |

A click outside a slider and its part (or its field) closes it (an Alt+click only probes), and a click on another knob opens
that one's in its place: one slider at a time is open. It goes under its part, or
above or beside it where that covers less of the drawing, and stays large enough to work when
the sheet is zoomed out. While it is closed, the knob's value is written there; a part whose symbol
has a field for the knob writes it in the field, always.
The other parts worked show their state beside them (`pressed`, `on`, `off`),
and an outline round the part, its name and its value, orange while a button is pressed or a
switch is on. A part whose
symbol has areas of its own for its controls (the DevKit's RST and BOOT, a keypad's keys, the
[`controls`](components.md#symbol-how-a-schematic-draws-it) of its file) has no
outline: each area is outlined in cyan; a button's is filled while it is pressed. Each change
is applied at the run's time and logged as an event of the run (`X1:position = 0.47`),
as `simf run --events` lists events; the window itself does not list the events yet.

## Glowing LEDs

A part whose component file has a [`[glow]`](components.md#glow-serial-and-instrument-for-a-schematic-editor)
table, such as the `led`, glows with the average current into its glow pin over the
last 20 ms of simulated time, divided by the current at which it is fully lit (the
LED's `irated`, 20 mA): linear, from dark at 0 (or a reverse current) to full at
`irated` and above. (The window reads both the current and a `color` as they are written: one
given by a formula, such as `color={k}`, shows as the default colour, though the simulation
uses the right one.) A light of its colour shows it, strongest at the middle of the part's
pins and fading out to nothing, under the symbol and its name; the pointer over it says
`XLED: 7.2 mA average over the last 20 ms, 36 % lit`. An average over 20 ms, not over
each frame of the window, because a frame covers only a few milliseconds of a slow
run, and a 490 Hz PWM would flicker.

A display's segments shine the same way, each by the current of its own LED, fully at the
display's `irated`, 10 mA: digits lit one after the other each show their share. A dim
segment is drawn as an eye sees it, not in proportion to its light: at a quarter of
`irated` it has about half of its colour. The symbol draws an unlit segment as dark as its
lines.

An RGB LED shows the mix of its three lights, each as strong as its own current.

The glow pin's current is recorded in every run of a schematic, batch or live, without
a probe, so a probe on the LED's pin, or an Alt+click on it, plots it without another
run. As for any [probed pin](gui-running.md#probes), this puts a 0 V source in series
with the pin, which can change the other results in their last digits from a
`simf run` without `--pin-current`.

## Turning motors

A motor's shaft turns on its symbol, and its speed is written beside it (`185 rpm`, negative
when it turns back); a servo's arm and a stepper's shaft stand at their angle (`90.0°`). They turn in simulated time:
in a run at half of real time, at half the speed. A DC motor's shaft faster than 300 turns a
minute is drawn at 300, because a screen would show it standing or turning back; what is written is the
real speed. Before Play they stand at 0. Any component can have
[one](components.md#shaft-a-part-of-the-symbol-that-turns).

## Sound

SimF plays no sound. A buzzer that sounds shows waves beside its symbol and its frequency (`440 Hz`,
`2.05 kHz`); a passive one, the frequency that the program gives it. Any component can have
[a sound](components.md#sound-a-part-that-sounds).

## Displays and lights

A character display shows its dots on its symbol, over its backlight, as its controller has them: the
text, the cursor and the characters of your own. Too low a contrast shows nothing, as on a
real one, and before Play the glass is empty. An OLED shows its dots on a dark glass, brighter or
dimmer with its contrast, and WS2812 lights show the colours that the program sets. A matrix with a
MAX7219 and digits with a TM1637 show their lights in their one colour, each as strong as the program asks. Even a weak
light is drawn so that it is plainly seen. Any component can have
[a screen](components.md#screen-where-a-displays-dots-are) or
[lights](components.md#pixels-lights-of-any-colour).

## A board's lamps

A board's own LEDs are small round lamps on its symbol, as the Serial monitor's RX and
TX lamps, which a component file gives with
[`[[lamp]]`](components.md#lamp-lights-on-the-symbol): they are drawn, not simulated,
and dark until a live run reads them. The `esp32c3_devkit`'s **PWR** lamp is lit
(red) while its 5V pin is above 4 V; its **RGB** lamp shows the colour SK68XX data on
IO8 sets, at full brightness (black is dark). A program lights it with esp-hal's driver
(`esp-hal-smartled`, over the RMT) or by driving GPIO8 itself.

## The viewer while live

When the run starts with Graphs empty (the first run, or every pane emptied), it shows
the [probes'](gui-running.md#probes) signals. The viewer streams the run's points: it
follows the newest stretch of time (the `.tran` stop time wide), and each pane's y axis
follows what is visible. A zoom or pan stops the following; **Follow** above the panes
starts it again. The legend shows each trace's newest value (`V(out) = 2.31 V`), the
pointer over a wire on the schematic its newest voltage, and each probe's tag its
newest value. A pin's current can be plotted while live if the run records it (a glow
pin, or one with a probe); another pin's (by Alt+click) is recorded from the next run
on. When the run stops, the tags go blank until the next run.

To keep memory bounded, the viewer thins old points as new ones come: first those the
lines do not need, and in a long run it merges the oldest into a band from their lowest
to their highest value; the stretch on the screen keeps the points it has (see
[Waveforms](waveforms.md#live-runs)). So a live run's points are not saved:
**File → Save results as…** saves only a batch run's results.

## The oscilloscope while live

When the schematic has an [oscilloscope](gui-instruments.md#oscilloscope), the drawer
turns to the **Instruments** tab as the first points come, and the scope sweeps the
newest points each frame, as a bench scope sweeps a live signal. Its keys and knobs
work during the run, and a change shows at once. They are the exception to the locked
schematic: a scope's settings are not part of the circuit, so they are kept on the part
(and saved with the schematic) even while it runs.

**RUN/STOP** on the panel and **Pause** are different. RUN/STOP freezes only the
scope's screen: the circuit goes on, and the meters, probes and viewer follow it.
Pause holds the whole simulation, and the scope with it. A scope that was not on the
sheet when the run started stays dark until the next run.

## The signal generator while live

A [signal generator](gui-instruments.md#signal-generator) works during the run too:
clicking it on the sheet opens the **Instruments** tab, where its panel is. Each change
takes effect at the run's time, as turning a real generator's knob does. A new
frequency or shape goes on from where the cycle was (a new frequency makes no jump),
and a new amplitude or offset changes at once. Only the value changed is sent: the
others stay as the part gives them, to every digit. A generator with a value written as
a formula keeps it, and its panel turns only OUTPUT during the run. **OUTPUT** opens and closes the output as a switch would.
Each change is logged as an event of the run.

The generator is not locked with the rest of the schematic, and what it was set to is
kept: when the run stops, the values it was left at are written to the part as one step
of Undo ("Signal generator X1: values from the run"), as a bench generator stays where
it was set. Values that did not change are not written. A sine of a higher frequency
needs more time points a second (64 a period at least), so the run may fall behind
real time sooner.

## Serial monitor

The drawer below the sheet has a **Serial monitor** tab whenever the schematic has a
part with a microcontroller (a board such as the `arduino_uno` or the
`esp32c3_devkit`, or a bare `atmega328p` or `esp32c3`); the number after its name
counts those parts. Nothing needs to be
placed or wired for it. A live run brings it to the front, unless the schematic has an
oscilloscope, whose panel comes first.

```text
┌ XUNO · Arduino Uno  Baud 9600 ▾  ● RX ● TX ┐┌ XU1 · ATmega328P  Baud 9600 ▾  ● RX ● TX ┐
│ Text  Hex  ☐ Echo  Clear  Pop out           ││ Text  Hex  ☑ Echo  Clear  Pop out          │
│ 512                                          ││ > hello                                    │
│ 1023                                         ││ hello                                      │
├──────────────────────────────────────────────┤├────────────────────────────────────────────┤
│ [Type, Enter to send ]  Ending Newline ▾ Send││ [Type, Enter to send ] Ending Newline ▾ Send│
└──────────────────────────────────────────────┘└────────────────────────────────────────────┘
 Show: ☑ XUNO  ☑ XU1      ☐ One log for all, with times
```

**A pane for each chip.** Each part with a microcontroller has a pane, in the order of
the schematic, side by side: one pane fills the width, two share it, and when they do
not fit at 360 px each the row scrolls sideways. **Show** below them chooses which are
shown. A pane shows:

- **the bytes its chip sent on its serial line** (an ATmega328P's USART0; an
  ATmega2560's or ESP32-C3's line of the tab chosen, below), read from the run's events (as
  [Microcontrollers](microcontrollers.md#talking-to-the-chip) describes them), in cyan.
  In **Text**, `\n` ends a line and tabs are shown as they are, `\r` is dropped (so
  `\r\n` is one line break), and any other byte that is not printable ASCII is shown as
  `\xFF`. **Hex** shows each line's bytes as two hex digits each, its `0A` included,
  sixteen bytes a row. A line longer than a row (256 bytes in Text) goes on over the
  next rows;
- with **Echo** (off at first, as in Arduino's Serial Monitor), each line typed into it,
  in orange, after `> `, at the time it was sent. A typed line ends the line the chip
  had begun before it (a prompt such as `Name? ` with no `\n`), so that the chip's
  answer shows below what was typed;
- **RX** and **TX** lamps, lit for 0.1 s of the run's time after the chip received a
  byte or sent one;
- **Clear**, which empties the pane, and **Pop out**, which puts the pane in a window of
  its own (**Dock**, or closing that window, brings it back).

**An Arduino Mega's lines.** The pane of an ATmega2560 has a tab for each of its four
serial ports, **USART0** to **USART3** (`Serial` to `Serial3` in a sketch). Typing goes into
USART0, the port of the board's USB connector. The pane shows it unless only others have sent, or
another tab was chosen. Each port has its own baud, 9600 at first: at another than the sketch's, its
bytes come out wrong. The settings of USART0 are kept as an
ATmega328P's (`serial.view`), the others' with the port's name (`serial.usart1.view`).

**An ESP32's lines.** Its pane has a tab for each of its three serial ports, **UART0**
(`Serial`), **UART1** and **UART2**, whichever pins the program puts them on. Typing goes into UART0, the
port of the board's USB connector; the others only listen.

**An ESP32-C3's lines.** Its pane has a tab for each of its lines, **USB Serial/JTAG**,
**UART0** and **UART1**, a tab in bold once its line has sent. It shows the tab
chosen last, or else UART0, the line its `[serial]` types into, unless only others have sent: then
the first that did. A pane that was typed into, set or cleared stays on its line. Each tab has its own screen, Text or Hex, Echo,
ending and baud. The DevKit prints on UART0 (its USB connector goes to a USB-to-UART
bridge); a bare chip with `usb=1` prints on its USB Serial/JTAG, as esp-println does when
a host is plugged in. Each line is typed into in its own way, and where one cannot be,
the typing line's place says why:

- **UART0** through GPIO20 (below, under Typing).
- **USB Serial/JTAG** as the computer on the chip's USB port, with no wire in the
  circuit: up to 64 bytes a packet, the next one once the program has read the last. A
  program that never reads leaves the rest waiting in the computer. With `usb=0` there is
  no computer: `No computer is on the chip's USB port (usb=0): this line only listens`; and
  on the DevKit, `The board's USB connector goes to its USB-to-UART bridge: type into
  UART0`.
- **UART1** has no pin of its own: the program picks one as it runs. Once it has, the tab
  proposes it: `UART1 receives on GPIO5.` and the key **Type into GPIO5**, which sets the
  tab's **RX pin** and restarts the run. The RX pin, `none` at first, can be chosen
  before too, and holds from the next Play: the line then goes through 1 kΩ, at 3.3 V, to
  that pin. A pin wired to something else is not proposed, and gets no line: `RX (GPIO5)
  is wired to V2's p: this monitor only listens`. On GPIO20, UART1 is typed into through UART0's line. GPIO12–17, the
  flash's, are not offered.

**A part of several chips.** A component of your own may hold two or more chips. Its
pane then has a tab for each line of each chip, named by the chip's path inside the part
as a run's events name it: `main:chip USART0`, `helper:chip USART0`. The chip that its
`[serial]` types into comes first; the others' lines only listen, but an ESP32-C3's USB
Serial/JTAG and UART1.

The monitor keeps the newest 64 KiB each chip sent (once it drops older bytes, its first
line kept may begin mid-line). What it shows stays after the run ends, until the next
one starts.

**Typing.** Type a line and press **Send** (or Enter): it is sent with the ending chosen
(none, `\n`, or `\r\n`), at the run's time, after whatever the line is still sending.
It goes into the chip's serial line, which a live run adds to the netlist that runs
(only there; the Netlist tab shows it while the run goes on): a `uart()` source with no
text behind a resistance to the chip's receive pin, as the component's
[`[serial]`](components.md#glow-serial-and-instrument-for-a-schematic-editor) table
says:

- **a board** (the `arduino_uno`): always, through 1 kΩ to D0, as the board's USB chip
  drives D0;
- **the DevKit** (`esp32c3_devkit`): always, through 100 Ω to RX (GPIO20, UART0), at
  3.3 V and 115200 Bd, as its USB-to-UART bridge drives RX;
- **a bare chip** (the `atmega328p`): through 1 kΩ to PD0, as a USB-serial adapter
  clipped onto it would, but only while nothing else is wired to PD0. When something
  is (another chip's TX, ground), the pane only listens, and says why in the line's
  place: `RX (pd0) is wired to XUNO's D1: this monitor only listens`. A voltmeter or an
  oscilloscope on PD0 does not count: they only read. While the adapter is there, its
  idle line holds PD0 high through 1 kΩ. A bare `esp32c3` is typed into the same way,
  through 1 kΩ to GPIO20, at 3.3 V and 115200 Bd.

**Baud** is the monitor's own rate, as in the Arduino IDE's monitor: set it to the one the
program gives its line (9600 at first, `Serial.begin(9600)`'s; 115200 for an ESP32-C3,
esp-println's). The monitor reads the chip's TX as a serial port at that rate does, 8 data
bits, no parity, 1 stop bit. **At another rate than the chip's, its text comes out as
garbage**, as on a real board: a C3 that prints at 115200 baud does not read at 9600. A
difference of a few per cent does no harm (an ATmega328P at 16 MHz makes 117647 baud of
115200). Every line has its own baud, 300 to 2000000, but the USB Serial/JTAG, which has
none and always reads right. Changed during a run, the new baud
holds at once, for what the chip sends and for what is typed (after what is still being
sent at the old one). The bytes reach the chip exactly as a
`uart()` source with that text and that `delay` would: the tests type into an Uno and
into a bare chip, each echoing what it receives, and compare the events with a batch
run of that source.

**One log for all, with times** shows, in place of the panes, one log of the shown
panes' lines in time order, each after the run's time of its first byte (of the bytes
kept) and its part:

```text
    1.442 ms  XUNO › 512
   32.645 ms  XU1  › > hello
   34.719 ms  XU1  › hello
```

An ESP32-C3's lines are named after its part (`U1 UART0 › blink 1`), and so are those of
a part of several chips (`X1 helper:chip USART0 › 1023`). A line still
being received shows where its first byte puts it. Typing goes through each
pane's own line, so the log has none: untick it to type.

**Saved with the part.** Each pane's Text or Hex, Echo, ending, baud and whether it is
shown are kept in its part's settings (`serial.view`, `serial.echo`, `serial.ending`,
`serial.baud`, `serial.shown`, written only when not the defaults; an ESP32-C3's per
line, `serial.uart0.view`, `serial.usb.echo`, …, UART1's pin as `serial.uart1.rx`, with `serial.shown` for the pane; in a part of
several chips, the first tab's chip has these keys and another's start with its path,
`serial.helper:chip:usart0.view`) and
saved with the schematic. Changing them is no step of undo, as a scope's knobs are not. Settings that
cannot be read keep their defaults and are listed in Messages, until the pane's
settings are next changed: that writes the defaults in their place. A key no line of
the chip reads (`serial.baud` on an ESP32-C3, whose lines each have their own;
`serial.uart0.view` on an ATmega328P; a chip's that the part does not hold) is listed
there too. A pane hidden under
Show closes its window if it was popped out. Whether the log is shown,
and which panes are popped out, are for the session only.

| | The monitor shows |
| --- | --- |
| Play | what each chip sends, as it comes; typing goes in at the run's time |
| Simulate › Run for… (or Run, with a `.tran`) | what each chip sent in the run (its first dataset); typing waits for Play |
| `.op`, `.dc`, `.ac` | nothing: "The Serial monitor shows a run in time: Play, or Simulate › Run for…" |
| after Stop | what was received, until the next run |

**A netlist open as text** has no parts, so its tab keeps a port picker in place of the
panes: **Port** chooses a chip that sent (its output; an ESP32-C3's by its line,
`X1 UART0`, `X1 USB Serial/JTAG`; when several chips of one part sent, each by its path
in it, `X1 a:chip`) or a `uart()` source of the netlist (typing only),
with the ending and Send as above. It has no baud there: a chip's bytes show as they were
sent.

What the monitor does not do yet: typing into a Mega's USART1 to USART3 or an ESP32's UART1 and
UART2, SoftwareSerial on
other pins, a warning when two chips' baud rates differ (the receiving chip gets wrong
bytes or frame errors, listed in the run's events), times in each pane, and logging to
a file.

## A chip's page

An ESP32 or ESP32-C3 whose program uses Wi-Fi often serves a web page. While the circuit plays, you
open that page and work the circuit with it. The **Network** tab, below the sheet when the
schematic has one of these boards or chips, shows a pane for each:

- **How its Wi-Fi stands.** SimF joins the chip's access point as a device would, or is the
  router of the network the chip joins. The chip's address is found by itself. A program
  that gives no addresses (it has no DHCP server) and asks for none needs it typed in
  **Chip's address**. If it has both an access point and joins a network, that is the access
  point's.
- **Port**: the chip's port the page is on, 80 unless you change it. SimF does not try
  others: each try would take one of the few connections a small program has. The port and
  the typed address are saved with the part (`network.port`, `network.address`).
- **Open in browser** opens a port of this computer that leads to the chip's, and gives its
  address (`http://127.0.0.1:…/`) to your browser. **Copy address** copies it. **Close**
  closes it.
- **Show here** (on Windows) shows the page in a small panel over the sheet, so that you turn
  a knob and see the page follow, or press the page's button and see the LED. It opens clear
  of the parts where there is room, and stays where you put it until you open another file.
  Drag its header to move it and its edges to resize it.
  The arrow opens the page in your browser, and the cross hides the panel. While a menu or a
  dialog is over it, the page hides: the system draws it above all the rest.
- **Access point's password**, when the chip's network has one, and **The network around the
  chip**: a program that joins a network finds one of the name it looks for, with any
  password. Type a name there, and a password or none, and it finds only that one: with
  another password it fails to join, as at home. These are not saved in the file.

While the run is paused the page waits. After Stop the port is closed, and after a restart
too, such as when you save the program: open the page again. It has the same address if that
is still free.

**Links in the page should be relative** (`/state`, not `http://192.168.4.1/state`): the
browser knows the page as `127.0.0.1`, and nothing on your computer is at the chip's own
address. A program that *redirects* its visitor to its own address, as WiFiManager does, works: SimF
puts the page's address there in its place.

A program that uses Bluetooth meets SimF's phone, in the **Phone** tab: see
[Wi-Fi and Bluetooth](radio.md#the-phone).

### What is safe, and what is not

A schematic may come from someone you do not know, and its program and its page with it.

- **Nothing listens** before you open a page, and after Stop. The port takes only this
  computer's connections, 16 at most. Other computers cannot reach it.
- **The chip reaches nothing**: no internet, no computer of your network, no port of this
  one. SimF makes no connection for it. A program that asks for an address outside is told
  that there is none, and Messages says which (the first 20).
- **The page is a web page** in your browser, and can do what any page can: it may load
  things from the internet and send there what you type in it. Do not type a real password
  in a page you did not write. It can do one thing more: to a browser, every port of
  `127.0.0.1` is one place for cookies. If another program of this computer has a page
  there with a login, such as a notebook server, its cookies are sent to the chip's program
  too, and the page may use them. For a page you do not trust, use **Show here**: it shares
  no cookies with your browser.
- **Another website** open in the same browser cannot read the chip's page: SimF refuses a
  request made under another name (its `Host`), or that says it comes from another site (its
  `Origin`, a WebSocket's always). It looks at every request of a connection. A plain request that does not say so still arrives, and
  that site does not see the answer, as with any device at home.
- **Inside the window** the page stays on its own address: a link to elsewhere is asked about,
  and opens in your browser; if you say no, it asks no more. It downloads nothing, gets no camera, microphone or position,
  has no developer tools, and is forgotten when its port closes. The web engine is
  Windows' own (WebView2); its working files are in `%LOCALAPPDATA%\SimF\WebView2`,
  or in a portable SimF's `SimF-data`.

It carries HTTP, WebSockets included, not HTTPS, requests sent in chunks or other protocols. A netlist open as text
has no Network tab.

## Firmware

A component's parameter that names a file (`file = true` in its component file: the
`atmega328p`'s and the `arduino_uno`'s `firmware` and `eeprom`, the `esp32c3`'s and the
`esp32c3_devkit`'s `firmware`) has buttons in the property pane:

- **Edit code** (for source code) shows the program in the [Code tab](gui-code.md).
- **New…** (beside the `firmware` of an ATmega328P, an ATmega2560, an ESP32, an ESP32-C3 or their boards) makes a
  new program beside the schematic (see [A program from
  nothing](gui-code.md#a-program-from-nothing)).
- **Browse…** picks the file: a sketch's `.ino`, a `.cpp` or `.c`, a `.hex` or `.eep`.
  Inside the schematic's folder it is stored relative to it, with `/`
  (`blink/blink.ino`), so that the schematic can be moved with its files; elsewhere, or
  before the schematic is saved, as an absolute path.
- **Folder…** (beside `firmware`, whose component file says `folder = true`) picks a
  folder, stored in the same way: a sketch's (`blink`, with its `blink.ino`) or a Cargo
  project's. A folder that is neither is refused, with what it lacks.
- **Open outside** opens it in the system's editor for that kind of file.

An ESP32-C3's `firmware` is an ELF file (pick it under **All files**) or a Cargo
project's folder. The window builds a Cargo project with cargo (see
[The ESP32-C3](microcontrollers.md#the-esp32-c3)) when the run starts; while
it builds, the status line says `Building U1's firmware with cargo…`, adding `(the
first build downloads its crates once: it may take minutes)` when the folder cargo
builds the project into is not there yet: `target` in the project, or in its workspace's
root, or what `build.target-dir` in a `.cargo/config.toml` says. cargo's errors are listed in Messages at the part, a problem per
error or warning with the lines cargo writes under it.

Source code is compiled with arduino-cli, as `simf build` does it (see
[The firmware](microcontrollers.md#the-firmware)). When it does not compile, Messages
lists the compiler's message, one line a problem
(`blink.ino:3:1: error: expected ';' before '}' token`) with the code the compiler shows
under it, each about the part, which is drawn in red. A line that names a place in a file is marked there, and its **Show** opens
it in the [Code tab](gui-code.md#errors).

**Rebuild on save.** Once a second, the window looks at the modification times of the
schematic's firmware files: the file a parameter names and, for source code, every
`.ino`, `.cpp`, `.c`, `.h`, `.hpp` and `.s` file of its folder; for a Cargo project,
its `Cargo.toml`, `Cargo.lock`, `build.rs`, `.cargo/config.toml` (or `.cargo/config`), `rust-toolchain.toml`
(or `rust-toolchain`), the `.x` linker scripts beside them and every `.rs` file under
`src/`, and what cargo reads outside it: its workspace's `Cargo.toml` and `Cargo.lock`,
the `.cargo/config.toml` and `rust-toolchain.toml` (or their old names) of the folders
above, and what a config file includes. The files
of other crates that it uses by path are not watched: save one of its own to build
again. A `Cargo.lock` that changes during a build or a batch run is taken as written by it and
starts no other build: if you ran `cargo update` meanwhile, press Play again. When one
changes:

- during a live run, the run stops and starts again from 0 s, building the firmware
  anew, as an upload resets the board (`blink.ino changed: rebuilt, run restarted`); a
  build that fails lists its errors and leaves the run stopped;
- while nothing runs, source code is built in the background, and the status line says
  how it went (`XUNO: built, …` with its size; `U1: built with cargo, …` for a Cargo
  project), or Messages lists its errors; a changed `.hex` or ELF is loaded by the next
  run;
- during a batch run, the next run builds it.

## Performance

Measured on the adaptor (the laptop on battery runs at about half speed): see
[Performance](performance.md#live-runs-phase-8g).
