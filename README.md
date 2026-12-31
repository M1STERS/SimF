<p align="center">
  <img src="crates/simf-gui/assets/icon.png" alt="SimF logo: an orange chip with an analog and a digital wave on its screen" width="160">
</p>

<h1 align="center">SimF</h1>

<p align="center">
  <b>An open-source electronics simulator that runs real microcontroller firmware inside the circuit.</b>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License: GPL-3.0-or-later"></a>
  <a href="https://github.com/M1STERS/SimF/releases/latest"><img src="https://img.shields.io/badge/version-0.1.2-informational" alt="Version 0.1.2"></a>
  <img src="https://img.shields.io/badge/Rust-1.88%2B%20(window%201.95%2B)-orange?logo=rust&logoColor=white" alt="Rust 1.88 or newer, 1.95 for the window">
  <a href="#made-with-ai"><img src="https://img.shields.io/badge/made%20with-AI%20assistance-8a63d2" alt="Made with AI assistance"></a>
  <a href="https://github.com/sponsors/M1STERS"><img src="https://img.shields.io/badge/sponsor-GitHub%20Sponsors-ea4aaa?logo=githubsponsors&logoColor=white" alt="Sponsor on GitHub"></a>
</p>

<p align="center">
  <a href="docs/src/gui.md#start-here">Beginner's guide</a> ·
  <a href="docs/src/microcontrollers.md">Microcontrollers</a> ·
  <a href="docs/src/components.md">Write a component</a> ·
  <a href="docs/src/roadmap.md">Roadmap</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

![An Arduino Uno running a sketch in SimF: a knob sets the brightness of a glowing LED, and the oscilloscope shows the PWM on pin 9](docs/src/images/arduino-live.png)

SimF is a mixed-signal circuit simulator written in Rust, with its own engine. Draw a circuit, press
**Play**, and turn its knobs while it runs. Put an Arduino board or an ESP32 in it and SimF builds
your program and runs it instruction by instruction, wired to the analog circuit around it. It also
reads SPICE netlists from the command line.

> **SimF is young.** Version 0.1.2 works, but expect rough edges. The [roadmap](docs/src/roadmap.md)
> says what is done and what is known to be missing.

## Features

### Press Play and measure

![A live run: a supply, a resistor and a glowing LED, a voltmeter reading its voltage, and the oscilloscope's front panel](docs/src/images/playing.png)

- One **Play** button runs any circuit live. Knobs, push buttons and switches work with the mouse,
  and LEDs glow with their current.
- Voltmeters, ammeters, a signal generator, and an **oscilloscope** with a lab scope's front panel.
- Probes show their values on the sheet.

### Real firmware, in the circuit

![An ESP32-C3 DevKit blinking an LED, with its Serial monitor](docs/src/images/esp32c3-devkit.png)

- **ATmega328P** (Arduino Uno and Nano) and **ATmega2560** (Arduino Mega): timers and PWM, USART, SPI, TWI, ADC, comparator, EEPROM, watchdog
  and sleep modes. They run your Arduino sketches, which SimF compiles with arduino-cli, or `.hex`
  files.
- **ESP32** (the 30-pin DevKit V1): both Xtensa cores running your Arduino sketches with FreeRTOS,
  with GPIO, UARTs, LED PWM, ADC, I2C, SPI, RMT, timers and Preferences.
- **ESP32-C3**: a RISC-V core that runs Arduino sketches and esp-hal programs built from a Cargo project, with GPIO,
  UARTs, USB Serial/JTAG, LED PWM, RMT, ADC, I2C, SPI, DMA, timers, watchdogs and light sleep.
- **Wi-Fi and Bluetooth** on both, simulated: open the chip's web page in your browser while the circuit plays,
  work its Bluetooth values or its serial line from SimF's own phone, or let two boards talk by ESP-NOW.
- A **Serial monitor** for every chip, and pin levels taken from the datasheets.

![An ESP32 with sensors, a servo and a ring of lights, and beside it the web page it serves, open in a browser](docs/src/images/smart-room.png)

### Write the program next to the circuit

![The Code tab: an Arduino sketch with completion](docs/src/images/code-tab.png)

The **Code** tab edits Arduino sketches and Rust projects, with colours, completion and errors at
their lines. Find and add Arduino libraries and crates without leaving the window.

### Parts to build with

More than 130 components in the box: 74HC logic, transistors, regulators, LEDs and light strips,
displays, motors and their drivers, sensors (temperature, distance, motion, light, weight), clocks, a
keypad and a joystick. Their values come from datasheets. Add the [models that vendors
publish](docs/src/vendor-models.md), import a [KiCad schematic](docs/src/kicad.md), or [write a part
of your own](docs/src/components.md).

### See the waveforms

![The waveform viewer: a resonance in decibels and degrees over frequency](docs/src/images/waveforms.png)

Zoom, cursors, several panes, and magnitude and phase for AC analyses. The viewer opens SimF's
results files and the `.raw` files of SimF, LTspice and ngspice.

### Make it yours

![SimF in its light theme, with the Appearance panel open](docs/src/images/appearance.png)

Five themes, among them a light one and one of high contrast, and an editor for your own that warns
when a colour is hard to read. Hide the panels you do not need and set the interface's size: the
window opens with the size and the panels you left.

**Help → Check for updates…** shows what is new in the latest SimF; you update, or keep your version.

### A real engine underneath

- **Analyses**: operating point, DC sweeps, transients, AC, noise, transfer functions, Fourier
  components, parameter sweeps on every core, and seeded Monte Carlo.
- **Devices from their published equations**: the SPICE3 diode, the Gummel-Poon transistor, the
  level-1 MOSFET, switches, and behavioral sources.
- **LTspice-flavored netlists**, with `.param`, `.subckt`, `.lib`, `.step` and more, so vendor
  op-amp models such as Texas Instruments' uA741 run unchanged. [What differs from
  LTspice](docs/src/ltspice-compat.md) is listed.
- **Digital logic** simulated by events and joined to the analog circuit by itself, with 27 74HC
  logic ICs included.
- **Components without Rust**: describe a part in a TOML file, with formulas and memory. The 555,
  the relay and the logic ICs are made this way. [Write your own](docs/src/components.md).

## Install

### Windows

Download one of these from the [latest release](https://github.com/M1STERS/SimF/releases/latest):

- **The installer**, `SimF-…-windows-x64.msi`: for your user only, without administrator rights.
  It adds SimF to the Start menu, and to the desktop if you leave that box checked, opens `.simf`
  files with it, and lets SimF update itself. You uninstall it from Windows' settings; your settings,
  themes and models stay in `%APPDATA%\SimF`, and compiled sketches and arduino-cli in
  `%LOCALAPPDATA%\SimF`: delete those folders if you want nothing left.
- **The portable one**, `SimF-…-windows-x64-portable.zip`: unpack it anywhere and open `simf-gui.exe`.
  It keeps its settings beside it, in `SimF-data`.

The files are **not signed yet**, so Windows may say that the publisher is unknown: **More info → Run
anyway**. Where Windows' Smart App Control is on, it does not let them run at all. To check that a file is the one that was
published, compare `Get-FileHash <file>` in PowerShell with its line in `SHA256SUMS.txt`.

### From source, on Windows, Linux and macOS

On Linux SimF is built and tested automatically, but its window has had little use there. On macOS it is not tested. You need
[Rust](https://rustup.rs) 1.95 or newer (on Windows, also the Visual Studio C++ Build Tools):

```sh
git clone https://github.com/M1STERS/SimF.git
cd SimF
cargo run --release -p simf-gui
```

### For the boards' programs

Circuits without a sketch need nothing more. Arduino sketches are compiled with
[arduino-cli](https://arduino.github.io/arduino-cli/) and the board's platform, which are not part of SimF. If they are
missing, Play offers to download them from their makers, and **Help → Set up Arduino boards…** does it at any time.
(On Linux and macOS, install arduino-cli yourself; SimF then installs the platforms.) For ESP32-C3 programs, rustup adds
what the example's `rust-toolchain.toml` names; if a target is missing, SimF tells you the command.

## Quick start

1. Open SimF. The start page has examples: choose **Arduino Uno: traffic lights**, or **New circuit**.
2. Click a part in the list, then the sheet, to place it. Join the parts with **Wire** (`W`).
3. Press **Play** (`F5`). Turn knobs with the mouse wheel and press buttons with a click.
4. Open **Instruments** or **Graphs** below the sheet to measure.

The [beginner's guide](docs/src/gui.md#start-here) builds a first circuit step by step.

### From the command line

```sh
cargo run --release -p simf-cli -- run tests/circuits/divider_op/circuit.cir
```

```text
Operating point
  V(in)   10 V
  V(out)  6.66667 V
  I(V1)   -3.33333 mA
  I(R1)   3.33333 mA
  I(R2)   3.33333 mA
```

Save the results with `--simr out.simr` (everything in one file), `--raw out.raw` or `--csv out.csv`. A microcontroller goes in a netlist too:
`X1 ... atmega328p firmware="blink/blink.ino"`. The command-line tool and the engine build on Rust
1.88.

## Documentation

| Page | What is in it |
|---|---|
| [The window](docs/src/gui.md) | The beginner's guide, live runs, instruments, the Code tab, themes |
| [Microcontrollers](docs/src/microcontrollers.md) | The boards' chips, their firmware and what is simulated |
| [Writing components](docs/src/components.md) | Your own parts, in TOML |
| [Vendors' models](docs/src/vendor-models.md) | Models published by the makers of chips: getting and adding them |
| [KiCad schematics](docs/src/kicad.md) | Simulating a schematic drawn in KiCad |
| [Differences from LTspice](docs/src/ltspice-compat.md) | What a netlist does differently in SimF |
| [Architecture](docs/src/architecture.md) | How SimF works inside, crate by crate |
| [Performance](docs/src/performance.md) | The benchmarks and their numbers |
| [Roadmap](docs/src/roadmap.md) | What is done and what comes next |

Vendor models are not included, because most of their licences do not allow it. [This
page](docs/src/vendor-models.md) says how to download one and add it.

## Made with AI

SimF is made with the help of AI, and we want you to know it. Most of its code, tests and
documentation were written by **Claude** (Anthropic) through Claude Code. The maintainer, Eddy
Moncada, decides what is built, approves the plan of each phase, tries the results by hand and is
responsible for what is published. Most of the commits made with Claude say so.

AI makes mistakes, and it can make them sound right. That is why the tests hold SimF to things that
can be checked: closed-form solutions, published equations and the parts' datasheets. If a result
looks wrong, please [open an issue](https://github.com/M1STERS/SimF/issues).

## Contributing

Bug reports, components, documentation and code are welcome: read [CONTRIBUTING.md](CONTRIBUTING.md)
first.

**You may use AI to contribute.** Say so in the pull request, understand what you send, and have
your agent follow [AGENTS.md](AGENTS.md), the rules for AI agents. One command runs every check, for
people and agents alike:

```sh
cargo xtask check
```

## Support the project

SimF is free and open source. If it helps you, you can support its development on **[GitHub
Sponsors](https://github.com/sponsors/M1STERS)**. Thank you!

## License

SimF is released under the [GNU General Public License v3.0 or later](LICENSE). © 2026 Eddy Moncada
Garcia.
