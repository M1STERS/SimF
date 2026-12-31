# The window

`simf-gui` is SimF's window: a schematic editor, a waveform viewer, and simulations run
from it, batch or live with parts worked by the pointer. It builds each circuit as the
`simf` command does, by writing the schematic's netlist and reading that, so the two
give the same results.

```sh
cargo run --release -p simf-gui                          # the start page
cargo run --release -p simf-gui -- examples/schematics/uno_pot_led.simf
simf-gui results.raw                                     # a waveform file on its own
```

It needs Rust 1.95 (the engine alone needs 1.88), and draws with the GPU through wgpu
(egui and eframe 0.37).

## Start here

This part is for a first visit: open the window, build a small circuit, run it,
measure it. It takes about ten minutes, and needs nothing but the window (the last
step, with an Arduino, also needs arduino-cli).

### The start page

Opened with no file, the window shows its start page:

![The start page: New circuit, Open…, the recent files and the examples](images/start-page.png)

- **New circuit** gives an empty sheet (Ctrl+N).
- **Open…** opens a schematic (`.simf`), or a netlist as text (Ctrl+O).
- **Recent** lists the last 8 files you opened or saved; a click opens one. Files
  deleted since are left out.
- **Examples** are built into the window: twelve on this page, among them a night light,
  traffic lights, a weather display, a smart room on a web page and a car driven by Bluetooth. Click one (or Tab to it and
  Enter), and a question says where its files will be saved: `Documents\SimF\examples`
  (a portable SimF's own `SimF-data\examples`), or
  **Choose another folder…**. **Save and open** saves a copy there, with its sketch if it
  has one, and opens the copy: change it as you like, the original stays as it was. If your
  copy is there already, **Open my copy** opens it as you left it. A file of the same name that
  you changed is never written over: SimF says which, and you choose another folder.

**File → Examples** has the same ones at any time, and under **More** the rest: a ring
of lights, a remote control, motors, a battery monitor, a filter, a divider, and one for each board. None of the Arduino sketches needs a library installed.

**Appearance…** changes the window's colours and size ([Themes and
appearance](gui-appearance.md)).

**File → Start page** shows the page again; **Back to …** returns to what is open.

The page also asks once whether SimF may look for a new version of itself ([Updates](#updates)).

### A first circuit: an LED and its voltage

A 5 V supply lights a red LED through 220 Ω. A voltmeter reads the LED's voltage, and
the oscilloscope shows the supply and the LED. Press **New circuit**, then:

1. **Place the parts.** Click a part in the list on the left, then click on the sheet
   to put it there; it stays in your hand for another one until you press **Esc**.
   Press **R** before the click to turn it, **M** to mirror it. Place a **Voltage
   source**, a **Resistor** turned once (R) to lie on its side, an **LED** to the
   right of it, a **DC voltmeter** above and to the right of the LED, and the
   **Oscilloscope** mirrored once (M), so that its inputs A to D face right. Each part
   gets its name as it is placed: `V1`, `R1`, `LED1`, `VM1`, `Scope1`.
2. **Wire them.** Press **W**, click the end of a pin, click the end of another: the
   wire goes across, then up or down (**Space** turns the corner the other way), or round
   the pins in its way. Press
   **Esc** when done. Wire the top of V1 to the resistor, the resistor to the top of
   the LED (its anode), and the LED's anode on to the voltmeter's **+**.
3. **Ground.** Press **G** and click the bottom of V1, the bottom of the LED and the
   voltmeter's **−** (or a short wire down from it). Every voltage is measured from
   ground.
4. **Connect the scope by name.** Wires far apart can share a name instead of a long
   wire: press **L**, click the wire at the top of V1, type `supply` and press
   **Enter**; then the same name on the scope's input **A**. Do the same with `led` on
   the wire at the LED's anode and on input **B**. Wires with the same name are
   connected.
5. **Set the values.** Click V1: the pane on the right shows its values. Type `5` in
   its value. Click R1 and type `220`.

![The first circuit, built](images/first-circuit.png)

The **Messages** tab, under the sheet, lists anything wrong (a part left
unconnected, two labels on one wire), each with a **Show** button that selects the
part and brings it into view. A triangle marks a warning, an eight-sided sign an error. Inputs C and D of the scope can stay free.

### Play and measure

Press **Play** (F5). The circuit runs live, in real time, as long as you let it.
**Esc** stops it.

![The circuit playing: the LED lit, the meter reading 1.83013 V, the scope's panel](images/playing.png)

- The **LED** glows: the brighter, the more current goes through it.
- The **voltmeter** reads **1.83013 V**: the LED's voltage at its current, from a model
  fitted to its datasheet's curve. The resistor has the rest of the 5 V, 3.17 V, so
  the current is 3.17 V / 220 Ω = 14.4 mA.
- The **Instruments** tab under the sheet opens the **scope's front panel**. Press
  **AUTOSET**: channel A shows the supply's 5 V and channel B the LED's 1.83 V, both
  flat, as DC is. The scope is a whole lab scope; [Instruments](gui-instruments.md)
  goes through it.
- Point at a wire to see its voltage; press **P** and click a wire (or a pin's end,
  for its current) to put a **probe** there: its value shows on the sheet, and the
  **Graphs** tab plots it.

Change R1 to `1k` (stop first: a live run locks the sheet), press Play again: the LED
dims, the current falls to about 3.3 mA, and the meter reads about 1.66 V.

A key that does nothing? Keys go to the window that has the focus: click it first
(Windows sends no keys to a window in the background).

### An Arduino and the Serial monitor

Choose **File → Examples → More → Arduino Uno: knob and LED**: an Uno whose
sketch reads a potentiometer on A0 and dims an LED on D9. Press **Play**: the window
builds the sketch with arduino-cli first (see [Microcontrollers](microcontrollers.md)
to install it), then runs it. Click the potentiometer and drag its slider, or turn the wheel over it:
the LED follows.

A sketch that prints shows its lines in the **Serial monitor** tab: add
`Serial.begin(9600);` to `setup()` and `Serial.println(analogRead(A0));` where you
want a line (**Code**, at the left of the toolbar, shows the sketch), and press **Play**
or save the file: the window builds it again. The picture shows the
monitor of a sketch that prints each new reading, after two turns of the knob:

![The Serial monitor showing the codes the Uno read](images/serial-monitor.png)

Type in the line at the bottom and press **Enter** to send text to the sketch.

### An ESP32-C3 in Rust

The example **ESP32-C3 DevKit: blink, button and Serial** is a DevKit board whose
Rust program (esp-hal, on embassy) blinks an LED on IO4 every 500 ms, prints
`blink 1`, `blink 2`, … on UART0, and prints `button` when BOOT is pressed. Its copy
holds the schematic and the program's Cargo project, `c3_blink`. Press **Play**: the
window builds the program with cargo first (it needs Rust and the target
`riscv32imc-unknown-none-elf`, see [Microcontrollers](microcontrollers.md#the-esp32-c3);
the first build downloads its crates once and can take minutes), then runs it. The
board's **PWR** lamp lights, the LED blinks, and the Serial monitor shows the count on
its **UART0** tab. Click **BOOT** on the board (its buttons are outlined in cyan):

![The ESP32-C3 example playing: the LED lit, UART0 showing the greeting, blink 1 and button](images/esp32c3-devkit.png)

Change `src/main.rs` in the [Code tab](gui-code.md) and save it: the window builds it again and restarts the
run.

The example **ESP32-C3 DevKit: a web page over Wi-Fi** makes a Wi-Fi network and serves a
page with a button for the LED and the knob's reading. Press **Play**, open the **Network**
tab below the sheet, wait until it gives the chip's address, and press **Open in browser**
(see [A chip's page](gui-live.md#a-chips-page)). The other examples with a radio, and what to try in
each, are in [Wi-Fi and Bluetooth](radio.md).

### Where next

| To… | Read |
| --- | --- |
| place, wire and edit parts, and save files | [Schematics](schematics.md) |
| run once, for a given time, or any SPICE analysis | [Running simulations](gui-running.md) |
| work knobs, buttons and switches while it runs | [Live runs](gui-live.md) |
| use the meters, the scope and the signal generator | [Instruments](gui-instruments.md) |
| change the colours, the size, the grid | [Themes and appearance](gui-appearance.md) |
| zoom, measure and compare waveforms | [Waveforms](waveforms.md) |
| write a board's program | [The Code tab](gui-code.md) |
| use an op amp or any model a vendor publishes | [Vendors' models](vendor-models.md) |
| simulate a schematic drawn in KiCad | [KiCad schematics](kicad.md) |
| put a picture of the circuit in a document | [Exporting a picture](schematics.md#exporting-a-picture) |
| get a newer SimF | [Updates](#updates) |
| use a board's Wi-Fi, or a phone by Bluetooth | [Wi-Fi and Bluetooth](radio.md) |
| know what the microcontrollers model | [Microcontrollers](microcontrollers.md) |

## The pages of this part

| Page | What it covers |
| --- | --- |
| [Schematics](schematics.md) | the window's layout, placing and wiring parts, the property pane, symbols, the `.simf` file, how wires become nets, exporting the netlist and pictures |
| [Waveforms](waveforms.md) | the viewer: panes, traces, zoom and pan, cursors, AC plots, `.step` families, files of millions of points |
| [Running simulations](gui-running.md) | Play, Run for… and Advanced analysis, the default transient, problems shown at their parts, `.op` values on the schematic, probes on the sheet and their values, netlists opened as text |
| [Live runs](gui-live.md) | open-ended runs paced to real time: knobs, buttons and switches worked by the pointer, glowing LEDs, the oscilloscope and the signal generator while live, the Serial monitor (a pane for each chip), a chip's web page over Wi-Fi, firmware rebuilt when its file is saved |
| [The Code tab](gui-code.md) | the programs of the circuit's boards, written in the window: new programs, files, keys, saving, errors at their lines, completion, and libraries |
| [Instruments](gui-instruments.md) | DC and AC voltmeters and ammeters: their faces on the sheet, what a reading is (the mean, or the RMS of the AC part, over a window of simulated time), ideal or with a resistance; the oscilloscope as a lab guide: its front panel, a first measurement, triggering, coupling, measurements, cursors; the signal generator: its panel, setting a value by knob or keypad, OUTPUT, what a change does during a run |
| [Themes and appearance](gui-appearance.md) | the five themes, making your own and sharing it, the interface's size, the grid, the instruments' screens |

## Setting up Arduino boards

SimF compiles sketches with arduino-cli and a platform for each family of boards. They are not part
of SimF. If Play or Run finds that one is missing, a window offers to download it; **Help → Set up
Arduino boards…** opens the same window at any time. It shows what is installed and what is not, with
the sizes, and marks what the circuit needs:

- **arduino-cli**, 18 MB, from Arduino, on Windows. SimF checks that it is the file that was
  published, and keeps it in a folder of its own (`%LOCALAPPDATA%\SimF\arduino-cli`; in a portable
  SimF, `SimF-data`). If you have the Arduino IDE 2 or an arduino-cli in `PATH`, SimF uses that one.
  On Linux and macOS the button opens arduino-cli's page: install it from there.
- **The platforms**, which arduino-cli downloads: `arduino:avr` for the Uno, Nano and Mega (about
  65 MB, 250 MB on the disk), and `esp32:esp32` for the ESP32 DevKit (about 2 GB, 7 GB on the disk).
  They go to Arduino's own folder, which the Arduino IDE uses too.

No program or platform is downloaded before you press **Download and install** (an arduino-cli that
was never used may fetch its list of platforms when SimF asks it what is installed). Each is under its own licence, and
the window has links to them. **Get the Arduino IDE instead** opens the IDE's page: it has a copy of
arduino-cli, and its Boards Manager installs the platforms. SimF does not install the USB drivers of
real boards; the Arduino IDE does.

**Stop** ends a download. What was already installed stays. A sketch that has to be compiled meanwhile
waits until the installation ends.

## Setting up Rust for the ESP32-C3

SimF builds the ESP32-C3's Rust programs with cargo, which comes with Rust. If a program cannot be
built because Rust is missing, or lacks something, a window offers to install it; **Help → Set up Rust for the
ESP32-C3…** opens the same window at any time. (Arduino sketches for the ESP32-C3 need `esp32:esp32`
instead: see above.)

- On Windows, **Download and install** gets Rust from its makers with their installer, rustup, which SimF
  checks first. It downloads about 160 MB and takes about 770 MB on the disk, in a folder of SimF's own
  (`%LOCALAPPDATA%\SimF\rust`; in a portable SimF, `SimF-data`). It does not need Microsoft's build tools, and it
  leaves any other Rust of the computer, and `PATH`, as they are. To remove it, delete that folder.
- If you have Rust, SimF uses yours, and offers its own copy only when yours lacks something.
- On Linux and macOS the button opens Rust's page. After installing it, run
  `rustup target add riscv32imc-unknown-none-elf`.

The first build of each program downloads its crates.

## Reporting a bug

**Help → Report a bug…** shows the text of a new report, with SimF's version and your system's.
**Open GitHub** opens it in your browser, where you write what happened and send it (you need a GitHub
account), and **Copy** copies it. SimF sends nothing by itself, and puts nothing of your circuit in it.

## Updates

**Help → Check for updates…** asks GitHub for the list of SimF's releases. If there is a newer one,
SimF shows what changed in every version since yours, and you choose:

- **Update** downloads the installer and checks that it is the file that was published. Then **Close
  and install** asks about unsaved work, closes SimF and starts the installer. It
  remembers whether you wanted a shortcut on the desktop.
- **Keep my version** changes nothing.
- **Skip this version** changes nothing either, and SimF says no more of that version by itself.

Only a SimF that its Windows installer put there updates like this. For the portable one, one you
built, or a version with no installer that SimF can check, the button is **Open its page**: the new
version's page opens in your browser, with its files.

SimF looks by itself, as it starts and once a day (again at the next start, if it was offline), only
if you say yes: on the start page, or with the
box in the window about updates. It says something only when there is a newer version, and waits until no circuit runs and no other
question is open. SimF sends nothing about you or your circuits; GitHub sees
your address on the network, as it does when you open its pages.

A look and a download use `curl`, which Windows 10 and 11 and macOS have, and most Linux systems.
Without it, SimF says so.

## The look

The window's own theme takes its colours from SimF's icon: a navy sheet, **orange for what you
touch** (Play, the tool in use, the selection, a part being placed, the controls
of a live run: knobs, and buttons and switches while on) and **cyan for what the circuit tells you** (voltages on the sheet, the first
trace, a live run's time). Currents are a softer blue, warnings yellow, errors red.
Each of the theme's text colours reads at 4.5:1 or more on each of its surfaces (WCAG
AA), as a test checks; greyed-out controls are fainter, as WCAG allows. The text is set in [Atkinson Hyperlegible
Next](https://www.brailleinstitute.org/freefont/), a typeface drawn by the Braille
Institute to keep letters that look alike apart (`l`, `I`, `1`; `O`, `0`), and values,
netlists and the Serial monitor in Atkinson Hyperlegible Mono; both are shipped with the
window under the SIL Open Font License (`crates/simf-gui/assets/fonts`). The icons are
drawn as lines, with no icon font, and each button's words are what a screen reader
reads. On Windows the icon is in `simf-gui.exe` too, for Explorer and the task bar.
There are other themes, a light one among them, and you can make your own: see [Themes and
appearance](gui-appearance.md).

## Tests without a screen

The window's tests drive it headless with `egui_kittest`: pointer and key events in,
the accessibility tree read back (labels, fields, values), no GPU. They cover editing,
the viewer, batch and live runs, firmware builds and the exit checks, and run in CI with
the rest. One of them builds and plays a circuit in the smallest window in each theme, and
looks at the texts at eight moments on the way: whole, with nothing over them, and readable.
What the GPU draws is checked by eye, on screenshots.

The pictures in this guide come from the same harness with its GPU renderer, drawn
offscreen (no screen capture), so that they can be made again after a change to the
look:
`cargo run -p simf-gui --example guide_shots` writes them to `docs/src/images/`. The top of
`crates/simf-gui/examples/guide_shots.rs` says what each needs installed.
