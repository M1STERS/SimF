# KiCad schematics

SimF can read a schematic drawn in KiCad and make one of its own from it: SimF's parts in
KiCad's places, joined as KiCad joins them. You then add a program, a scope or a meter, and
press Play. KiCad does not have to be installed, and its file is not changed.

SimF reads the `.kicad_sch` files of **KiCad 8 and later**. A file of an older KiCad must be opened
and saved in a current one first.

## In the window

Use **File → Import KiCad schematic…**, or drop the `.kicad_sch` file on the window. If the file
answers every question, the circuit opens. Otherwise a dialog asks:

- **Parts that SimF does not have.** Choose one of SimF's parts for each, or **Leave it out**.
  Parts of one kind are one question. When a pin's name is not one of the chosen part's, choose
  the pin too. **Leave out the rest** answers for all that have no answer yet. The wires of a
  part that is left out stay. Parts that have no number yet are `U?1`, `U?2` here.
- **Supplies.** KiCad's `+5V` or `VCC` symbol names a net, but does not say what feeds it. SimF
  proposes the voltage in the name and adds a voltage source; type it when the name has none. Tick
  **The circuit makes it** when a part of the circuit gives that voltage. A second ground, such as
  `AGND`, is joined to the first by a source of 0 V.

The circuit opens as a new one, not saved yet: **Save** proposes KiCad's folder and name. A list then says which
parts were left out, and what to look at before you press Play.

A model that a KiCad part names as a subcircuit is not a part of SimF's yet. Drop its file on the
window while the dialog is open: SimF adds it (see [Vendors' models](vendor-models.md)), and it is
then in the dialog's list.

## On the command line

```sh
simf import board.kicad_sch                # writes board.simf beside it
simf import board.kicad_sch -o sim.simf --part U3=lm358 --supply VCC=5 --leave-out J1,U7
```

When something must be answered first, `simf import` writes no file, and says what is missing and
the option that answers it:

| Option | What it says |
| --- | --- |
| `--part U3,U4=lm358` | the SimF component of these parts (`simf components` lists them) |
| `--pins U3:1=out,2=inn` | which of KiCad's pin numbers is which of its pins; `-` for not connected |
| `--leave-out U7` | parts to leave out |
| `--supply VCC=5` | a supply's voltage; `none` if the circuit makes it |
| `--replace` | write over the schematic if it exists |

Without `--supply`, the voltage in a supply's name is taken without a question. The command lists
the sources it added.

## What becomes what

| In KiCad | In SimF |
| --- | --- |
| Resistors, capacitors, inductors, batteries | the same, with their values. `4k7`, `100nF 50V` and `1M` (mega) are read as people write them. A value that could be two, such as `5-20pF`, is not guessed: give it before Play. |
| 1N4007, 1N4148, 1N5819, BC547, BC557, 2N2222, 2N3904, 2N3906, TIP120, 2N7000, IRLZ44N, IRF540N | SimF's part of that name, by the part's value |
| Other diodes and bipolar transistors | SPICE's default model stands in, and the list says so. |
| Zener diodes | SimF's `zener`, for a voltage in its value from 3.3 to 24 V or a name from 1N4728A to 1N4749A. At another voltage, a diode that breaks down there. Without one, its model must be given before Play. |
| Other MOSFETs | the transistor, whose model must be given before Play |
| LEDs of one or three colours, LED bars (HDSP-48xx), buttons, switches, potentiometers, NTCs, photoresistors, motors, buzzers, 7-segment displays, character displays, relays | SimF's part of the same kind, where it has one. The colour of a light comes from the symbol's words; otherwise it is red, and the list says so. |
| The 74HC logic that SimF has | the same chip. Another family, such as 74LS, gets the HC one, and the list says so. |
| 555, LM741, LM358, LM393 and LM339 (each amplifier or comparator is a part), LM35, L298, L293D, ULN2003, PCF8574, PC817, L7805, AMS1117-3.3, LM317, WS2812B, DHT11, DS18B20, TSOP38238, Pololu's A4988 board | the same |
| BME280, BMP280, MPU-6050, DS1307, DS3231M | the module that has the chip, with its pull-up resistors and, for a clock, its battery and crystal. The list says so. A BME280 or BMP280 wired for SPI is asked. |
| Arduino Uno and Nano, ATmega328P, ESP32 and ESP32-C3 modules | the board or the chip. Give it its program after the import. |
| Fields of KiCad's own simulator (`Sim.…`) | sources, passive parts, and `.model` cards of a file that is there: the card's text is copied. `Sim.Pins` says which pin is which. |
| SPICE commands in a text on the sheet | the simulation command, the directives and the `K` lines that couple inductors |
| Connectors, test points, mounting holes, parts and sheets marked "do not populate" or "exclude from simulation" | left out, and the list says so |
| JFETs, IGBTs, other Darlingtons and transistors with resistors inside | asked: SimF has no part for them |

**Sheets inside sheets** are read too. SimF has one sheet, so they are drawn beside each other, and
labels join them.

**Drawing.** Where SimF's part has other sizes than KiCad's, short wires join the pins, or labels
do. After drawing, SimF compares the nets of the parts it drew with KiCad's, pin by pin, and draws a
net that differs again with labels. If one still differs, the import is refused.

A pin that SimF's part does not have, such as the offset pins of an LM741, is asked when something
is on it. Only a board or a microcontroller is imported without it, and the list names the pin.

## What it does not do

- **Buses** are not read. A schematic with one is refused, with the bus's name and line.
- SimF does not write KiCad files, and does not read boards (`.kicad_pcb`) or symbol libraries.
- A schematic with more than 50,000 symbols, wires and labels, or 200,000 pins, is refused.
- Nothing about footprints, tolerances or ratings is kept.
