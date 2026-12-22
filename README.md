# SimF

An open-source electronics simulator written in Rust, with its own simulation engine.

The goal is a mixed-signal simulator that can also run real microcontroller firmware
(AVR ATmega328P first, then ESP32-C3) alongside the analog circuit. It should make new
components easy to create, use every CPU core and, optionally, the GPU. The models
follow the published equations and SPICE3 practice.

> **Status: early development.** Phases 1 to 10 are done: phase 1 brought linear DC
> analysis, and phase 2 transient analysis. Phase 3 added Newton-Raphson for nonlinear
> devices; diodes, bipolar transistors, MOSFETs and switches; parameters, subcircuits
> and included model files; and AC small-signal analysis. SimF solves DC operating
> points, DC sweeps, transients and frequency responses. Phase 4 made it faster. It
> added benchmarks and a sparse solver: a 1,000-unknown inverter chain went from 43 s to
> 0.44 s. `.step` sweeps run their steps in parallel, 5.65 times faster on 8 cores, and
> Monte Carlo analysis runs on them. Evaluating devices in parallel was measured and
> left out: 1.03 to 1.11 times faster on 8 threads, below the 1.2 it had to reach. Phase
> 5 added the component system: behavioral sources whose formulas SimF differentiates
> itself, vendor behavioral models such as Texas Instruments' LM358, and components
> written as TOML files with no Rust, which can have memory (a 555's flip-flop, a
> relay's armature). SimF ships four, a thermistor, a potentiometer, a 555 and a relay,
> each checked against the equations it models. Phase 6 added digital logic, simulated
> by events and joined to the analog circuit wherever a logic pin meets an analog node.
> LTspice's digital parts run unchanged, and 27 74HC logic ICs ship as component files
> that follow their supply and match their datasheets. Phase 7 added a microcontroller
> running real firmware: an ATmega328P core, the scheduler that runs a program ahead of
> the circuit's solver and rolls it back, and the chip in circuits: its pins' levels and
> thresholds from the datasheet over the supply, its fuses and start-up, the power-on
> reset, the brown-out detector and the RESET pin. Netlists place it as the shipped
> component `atmega328p`, running a program written as an Arduino sketch, a `.cpp` or a
> `.c`, which SimF compiles with arduino-cli, or a `.hex`; `simf build` writes the
> `.hex` for another simulator or a board
> ([Microcontrollers](docs/src/microcontrollers.md)). The three timer/counters run in
> every mode with their PWM outputs, Timer1's input capture and the T0/T1 clock pins,
> Timer2 also from its 32.768 kHz watch crystal, and PRR stops each one (Timer2 only
> while it runs from the CPU's clock), so a sketch's `delay()`, `millis()` and
> `analogWrite()` (on all six PWM pins) work. USART0 (also synchronous and as an SPI
> master), SPI and TWI run on their pins, so `Serial`, `SPI` and `Wire` work, two chips
> talk over a netlist, and a `uart()` source types into one; `simf run --events` lists
> the bytes they exchange. The ADC converts a pin's voltage at its sample's instant,
> where the solver puts a time point (`analogRead()`, `analogReference()`), and the
> analog comparator runs with its propagation delay. The EEPROM writes with the
> datasheet's times (and can start from an `eeprom` file), and the watchdog interrupts
> or resets the chip (WDTON too). The six sleep modes stop what the datasheet says they
> stop and wake with its start-up times, from INT0/INT1, a pin change, the watchdog,
> Timer2 in Power-save or the ADC; `sleep_bod_disable()` turns the BOD off while asleep.
> Six Arduino sketches (a blink, PWM through RC filters, an interrupt from a button,
> `analogRead()`, a Serial echo, Power-down with the watchdog and the EEPROM) give in
> SimF what the datasheet's arithmetic gives, and so does a seventh (two chips over
> `Wire`). SimF runs a sketch at about a third of real time. Phase 8 added the window,
> `simf-gui` ([The window](docs/src/gui.md)): a schematic editor whose `.simf` files
> `simf` runs too, through the same netlist; a waveform viewer for SimF's and LTspice's
> `.raw` files; simulations run from the window; and live runs paced to real time or
> slower, in which a potentiometer's knob, a push button and a toggle switch are worked
> with the pointer, LEDs glow with their current, and a serial terminal talks to an
> Arduino Uno. Its exit check builds an Uno, a potentiometer and an LED with the
> pointer, runs the sketch live, and checks the LED's current against the datasheet's
> arithmetic to 0.5 % at three positions of the knob (0.014 % in the recorded run).
> Phase 9 made the window a beginner's: a dark look from the app's icon, one **Play**
> button that runs any schematic live, probes that show their values on the sheet,
> voltmeters, ammeters, an oscilloscope with a lab scope's front panel, a signal
> generator, a Serial monitor with a pane for each chip, part names such as `LED1`, and
> a start page with the recent files and built-in examples, with a [beginner's
> guide](docs/src/gui.md#start-here). Its exit check builds a supply, a resistor, an
> LED, a voltmeter and the scope from the start page, presses Play, and finds the meter
> at the LED's voltage solved by hand from its model. Phase 10 added an ESP32-C3: a
> RISC-V core and the chip around it, booting esp-hal programs built from a Cargo
> project, with its timers, watchdogs, interrupts, pins in the circuit, UARTs, USB
> Serial/JTAG, LED PWM, ADC1, I2C, SPI and light sleep, and the DevKit board in the
> window. Its exit check runs 8 of esp-hal's own examples in circuits, built from
> esp-hal's release tag, and plays the start page's ESP32-C3 example in the window. See
> the [roadmap](docs/src/roadmap.md).

## What works today

- Netlists in LTspice-flavored SPICE: `R`, `C`, `L` (with `Rser`), `K`, `V`, `I`, `E`,
  `G`, `F`, `H`, `B`, `D`, `Q`, `M`, `S`, `W`, `X`, `A`; `PULSE`, `SIN`, `EXP` and `PWL`
  sources;
  `.model` (`D`, `NPN`, `PNP`, `NMOS`, `PMOS`, `SW`, `CSW`), `.op`, `.dc`, `.tran`
  (with `uic`), `.ac`, `.ic`, `.nodeset`, `.options`; SPICE number suffixes (`1k`,
  `4.7u`, `1Meg`...).
- AC analysis: `.ac dec|oct|lin N fstart fstop`, with `AC magnitude [phase]` on `V`
  and `I` sources. The circuit is linearized at its operating point, with the
  small-signal capacitances of every diode and transistor.
- Parameters and expressions: `.param`, and `{expressions}` wherever a number goes,
  with arithmetic, `**`, comparisons, `?:`, `if`, the usual functions, `table`, and
  user functions (`.func`).
- Parameter sweeps: `.step` of a parameter, a source or a model parameter (`list`,
  `lin`, `dec`, `oct`), up to three nested. The runs use every core (`--jobs N` sets
  how many threads) and give the same results whatever the number of threads. They
  are saved as one stepped `.raw` file, as LTspice writes them.
- Monte Carlo analysis: LTspice's random functions (`mc`, `flat`, `gauss`) and those
  of ngspice and HSPICE (`agauss`, `gauss`, `aunif`, `unif`, `limit`), with
  `.step param run 1 N 1`. The same netlist gives the same values every time, with
  any number of threads; `.options seed=N` draws another set.
- Subcircuits: `.subckt` with default parameters, `X` instances that override them,
  subcircuits and `.model`s defined inside a subcircuit, nested to any depth.
- Model files: `.include` and `.lib file`, found next to the netlist or in the library
  folders given with `--lib`. UTF-8 and UTF-16 files are read.
- SPICE2 `POLY` controlled sources (`E`, `G`, `F`, `H`), which vendor macromodels use.
- Behavioral sources: `B` with `V=` or `I=`, and `E`/`G` with `VALUE=` or `TABLE`, whose
  value is a formula of node voltages, branch currents and `time`. Their derivatives,
  which Newton's method and AC analysis need, are computed automatically.
- PSpice's `VSWITCH` and `ISWITCH` switch models and resistor models (`RES`), so newer
  vendor models such as Texas Instruments' LMx58B/LM2904B run unchanged.
- Component files: a component written in TOML, with no Rust, as a list of parts
  (resistors, capacitors, inductors, sources, switches, diodes, transistors and other
  components) whose values are formulas. State variables and rules give it memory: a
  rule fires at the time its condition becomes true, located to a billionth of the
  simulated time. Digital parts (gates, flip-flops, tri-state buffers and logic
  expressions) follow a supply as a CMOS IC's do. An `X` line uses `<name>.toml` like a
  subcircuit. SimF ships `ntc`, `potentiometer`, `timer555`, `relay` and 27 74HC logic
  ICs, each checked against its datasheet: gates (00, 02, 04, 08, 10, 11, 20, 21, 27,
  30, 32, 86, 4002, 4075), Schmitt triggers (14, 132), tri-state buffers (125, 126,
  244), D and JK flip-flops (74, 73, 107, 112), shift registers (164, 165, 595) and a
  BCD to 7-segment decoder (4511); [Writing components](docs/src/components.md) shows
  how to write your own.
- Digital logic, simulated by events: values 0, 1, X and Z, inertial delays, and
  output ramps that each load reads at its own threshold. LTspice's `A` devices (gates,
  Schmitt triggers, D and SR flip-flops) run unchanged. A net between logic pins adds
  nothing to the circuit's equations; where a logic pin meets an analog node, SimF joins
  the two itself: an input reads the node's voltage, its crossing located exactly in
  time, and an output drives the node through its resistance, and its pin currents are reported. The logic's operating point is found with the circuit's (a loop with
  none is an error naming its gates), `.dc` sweeps carry its state, and in `.ac` each
  output is its resistance.
- The SPICE3 diode: saturation current, emission coefficient, series resistance,
  junction and diffusion capacitance, reverse breakdown.
- The Gummel-Poon bipolar transistor: Early effect, high injection, leakage currents,
  current-dependent base resistance, junction and diffusion charges.
- The level-1 MOSFET (Shichman-Hodges): body effect, channel-length modulation, bulk
  diodes, junction and overlap capacitances, Meyer's gate capacitance.
- Voltage- and current-controlled switches with hysteresis.
- Newton-Raphson with SPICE3's junction limiting, and gmin and source stepping when a
  DC solution does not converge on its own.
- Dense and sparse LU solvers (both from faer). The sparse one, with a fill-reducing
  column order, is the default: it was never measured slower than the dense one, and
  it handles circuits of tens of thousands of unknowns.
- Transient analysis with the trapezoidal rule, Gear-2 or Backward Euler, step size
  set by the local truncation error, and source corners hit exactly. No trapezoidal
  ringing after corners.
- SPICE3 semantics: ideal inductors unless `Rser` is given, `ic=` applied with `uic`,
  SPICE3 waveform defaults, and `.options rshunt` for circuits whose nodes have no DC
  path. LTspice syntax is read, but its hidden defaults are not copied (see
  [Differences from LTspice](docs/src/ltspice-compat.md)).
- Clear errors for common mistakes, with line numbers: floating nodes, nodes only
  capacitors connect (in DC analyses), loops of voltage sources (including ideal
  inductors), unknown control sources, duplicate names.
- Results printed to the terminal (AC values as magnitude and phase) or saved as CSV
  or as LTspice-format `.raw` files, which LTspice opens as waveforms or Bode plots.

## Quick start

Install Rust from <https://rustup.rs> (on Windows this also needs the Visual Studio C++
Build Tools), then:

```sh
cargo build --release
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

Save results with `--raw out.raw` (LTspice format) or `--csv out.csv`. Transients
usually have too many points to print, so save them and plot them, for example by
opening the `.raw` file in LTspice:

```sh
cargo run --release -p simf-cli -- run tests/circuits/tran_rlc_underdamped/circuit.cir --raw rlc.raw
```

The window opens a schematic, or its start page with the examples and the
[beginner's guide](docs/src/gui.md#start-here) to go with it (it needs Rust 1.95; the
engine alone builds on 1.88).
With arduino-cli installed, this one runs an Arduino sketch live: press **Play** and
turn the potentiometer with the mouse wheel:

```sh
cargo run --release -p simf-gui -- examples/schematics/uno_pot_led.simf
```

An AC analysis prints each phasor as magnitude and phase. For an RC low-pass filter
with its corner at 159 Hz:

```text
* RC low-pass
V1 in 0 AC 1
R1 in out 1k
C1 out 0 1u
.ac dec 1 10 100k
.end
```

```text
AC Analysis (5 points)
  frequency           V(in)                   V(out)                     I(V1)                   I(R1)                   I(C1)
      10 Hz  1 V @ 0.00 deg   998.032 mV @ -3.60 deg   62.7082 uA @ -93.60 deg  62.7082 uA @ 86.40 deg  62.7082 uA @ 86.40 deg
     100 Hz  1 V @ 0.00 deg  846.733 mV @ -32.14 deg  532.018 uA @ -122.14 deg  532.018 uA @ 57.86 deg  532.018 uA @ 57.86 deg
      1 kHz  1 V @ 0.00 deg  157.177 mV @ -80.96 deg   987.57 uA @ -170.96 deg    987.57 uA @ 9.04 deg    987.57 uA @ 9.04 deg
     10 kHz  1 V @ 0.00 deg  15.9135 mV @ -89.09 deg  999.873 uA @ -179.09 deg   999.873 uA @ 0.91 deg   999.873 uA @ 0.91 deg
    100 kHz  1 V @ 0.00 deg  1.59155 mV @ -89.91 deg  999.999 uA @ -179.91 deg   999.999 uA @ 0.09 deg   999.999 uA @ 0.09 deg
```

`--stats` prints, after the results, how much work the simulation did (Newton
iterations, factorizations, time steps) and where the time went. `--events` prints the
rules of components that fired, and when (see
[Writing components](docs/src/components.md#memory-states-and-rules)). `--solver dense` or
`--solver sparse` forces a linear solver; the default is the sparse one, and the
results are the same either way. `--pin-current x1.a` records the current into pin `a`
of the subcircuit or component instance `X1` as `I(X1:a)` (through a 0 V source in
series with the pin); it can be given several times.

A netlist's `.include` and `.lib` files are looked up next to it. Give other folders
with `--lib <dir>`, which can be repeated:

```sh
cargo run --release -p simf-cli -- run amplifier.cir --lib library/third-party
```

An `X` line can name a component file instead of a `.subckt`: `X1 out 0 ntc temp=40`
uses `ntc.toml`, looked up next to the netlist, then in the `--lib` folders, then among
the components shipped with SimF. `simf components` lists the components a netlist in
the current folder can use, and `simf components ntc` shows one's pins and
parameters:

```text
ntc: NTC thermistor, B-parameter equation
  from: shipped with SimF
  usage: Xname a b ntc [r25=10k] [beta=3950] [temp=25]
  pins: a b
  parameters:
    name  default  unit  range       description
    r25   10k      ohm   >= 0        Resistance at 25 degC
    beta  3950     K     >= 0        B constant (B25/85 in most datasheets)
    temp  25       degC  -55 to 150  Temperature of the thermistor
```

A microcontroller runs its program in the circuit: `X1 ... atmega328p
firmware="blink/blink.ino"` names an Arduino sketch, which SimF compiles with
arduino-cli (install it, or the Arduino IDE 2, with the board's core). `simf build
circuit.cir` writes each program's `.hex` beside its source, for another simulator or a board.
See [Microcontrollers](docs/src/microcontrollers.md).

## Monte Carlo

Random functions give parts a tolerance, and `.step` runs the circuit many times:

```text
* A divider of two 1 % resistors, 1,000 times
V1 in 0 1
R1 in out {mc(1k, 0.01)}
R2 out 0 {mc(1k, 0.01)}
.step param run 1 1000 1
.op
.end
```

`mc(1k, 0.01)` is uniform between 990 Ω and 1,010 Ω. `agauss(1k, 10, 3)` is normal
around 1 kΩ, with 10 Ω at three sigma. The page
[Differences from LTspice](docs/src/ltspice-compat.md#monte-carlo-functions) lists
every function. Values are drawn as follows:

- **A `.param` holding a random function** is drawn once per run, so all its uses
  share the value. That's how parts that vary together are written.
- **A function in an element's `{}`** draws that element's own value.
- **Each subcircuit instance** draws its own parameters.

Save the runs with `--csv` and compute statistics from it: each row starts with its
run's step values. The runs give the same values every time SimF runs them, so a
result can be reproduced; `.options seed=N` draws another set.

## Component libraries

SimF has three kinds of component models:

1. **Built-in:** the devices of the engine (`simf-core` and `simf-devices`).
2. **Written for SimF** by its users and developers: component files such as those in
   `library/components/` (see [Writing components](docs/src/components.md)), and
   SPICE models such as the op-amp macromodel in `tests/models/opamp_boyle.lib`.
   The components in `library/components/` ship with SimF, built into the program.
3. **Third-party:** models published by component vendors. SimF does not ship them,
   because their licences differ and most do not allow redistribution. You download
   the files you need from the vendor and put them in `library/third-party/`, whose
   [README](library/third-party/README.md) says where each file comes from. Git ignores
   the rest of that folder.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/simf-core` | The engine: circuit model, MNA equations, solvers, analyses, ideal elements |
| `crates/simf-devices` | Semiconductor models: SPICE3 diode, Gummel-Poon BJT, level-1 MOSFET, switches |
| `crates/simf-digital` | The event-driven digital engine and its bridges to the analog circuit |
| `crates/simf-mcu` | Microcontrollers in a circuit: the `Mcu` trait, pins and inputs, the scheduler that runs a program ahead of the solver; compiling firmware with arduino-cli, building Rust firmware with cargo |
| `crates/simf-avr` | The ATmega328P emulator: core, memories, I/O ports, the three timer/counters (Timer2 also asynchronous), USART0, SPI, TWI, the ADC, the analog comparator, the EEPROM, the watchdog, the sleep modes and PRR; the chip in a circuit (pins, fuses, reset, clock) |
| `crates/simf-riscv` | A RISC-V core (RV32IMC, Zicsr, Zifencei, machine and user modes, PMP, triggers, traps) behind a memory-bus trait, and an ELF32 reader; the ESP32-C3 runs on it |
| `crates/simf-esp32c3` | The ESP32-C3 emulator: the core as the C3's, the memory map and flash image, the ROM functions in Rust, the chip's own CSRs, the peripherals esp-hal's start and printing need (clocks, SYSTIMER, USB-Serial-JTAG output, eFuse, RNG), UART0 and UART1, the LED PWM, ADC1, the I2C master, SPI2, light sleep with the RTC timer and its alarm, the interrupt matrix and controller, the timers' alarms, the watchdogs and the resets, the pins (GPIO, IO MUX and matrix, pin interrupts, strapping) with the datasheet's electrical values, EN, the supply and the brown-out detector; esp-hal programs boot, print, take interrupts, reset, drive and read pins, use those peripherals and sleep, on an `X` line of a netlist (the shipped `esp32c3`, its firmware an ELF or a Cargo project SimF builds), and in the window: its symbol, the `esp32c3_devkit` board with RST, BOOT and its LEDs, a Serial monitor tab per line, and a start-page example |
| `crates/simf-netlist` | SPICE netlist parser (parameters, subcircuits, included files, component instances, microcontrollers with their firmware) and runner |
| `crates/simf-expr` | The expression language: parameters, formulas and their derivatives |
| `crates/simf-components` | Component files: components written in TOML, read and checked |
| `crates/simf-io` | `.raw` (LTspice/ngspice) reader and writer, CSV output |
| `crates/simf-cli` | The `simf` command-line tool |
| `crates/simf-bench` | Generated circuits of any size, and the benchmarks |
| `xtask` | Developer tasks: `bench`, `check-docs`, `regen-arduino`, `test-arduino` |
| `tests/circuits` | Test circuits |
| `tests/sketches` | Arduino sketches the tests run |
| `tools/arduino` | The Docker image with arduino-cli for the tests that compile firmware |
| `tests/models` | Model files written for SimF that test circuits include |
| `library/components` | The component files shipped with SimF (built into the program) |
| `library/third-party` | Where you put vendor models you download (not in the repository) |
| `docs` | Design documentation (mdBook) |

## Benchmarks

```sh
cargo xtask bench           # every benchmark; prints a Markdown table
cargo xtask bench --quick   # fewer samples, about 40 seconds
```

The benchmarks simulate generated circuits (resistor grids, RC and diode ladders,
CMOS inverter chains and ring oscillators, op-amp chains, digital inverter chains) of
increasing size. See
[docs/src/performance.md](docs/src/performance.md) for the circuits and the current
numbers.

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## License

SimF is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. See [LICENSE](LICENSE).
