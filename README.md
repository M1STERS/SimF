# SimF

**An open-source mixed-signal electronics simulator in Rust, with its own engine, that
runs real microcontroller firmware inside the circuit.**

SimF solves analog circuits from SPICE netlists or schematics, simulates digital logic
by events, and runs unmodified firmware for an ATmega328P (Arduino) or an ESP32-C3
(esp-hal) against the circuit around it. It has a desktop window with a schematic
editor, live runs with knobs, buttons, LEDs and lab instruments, and a waveform
viewer. Every model follows its published equations.

![A live run in the SimF window: a supply, a resistor and a glowing LED, a voltmeter reading 1.83013 V, and the oscilloscope's front panel](docs/src/images/playing.png)

> **Version 0.1.0.** Phases 0 to 10 of the [roadmap](docs/src/roadmap.md) are done.
> SimF is young: expect rough edges, and see the roadmap for what is known to be
> missing.

## Highlights

- **Its own engine.** Modified nodal analysis, Newton-Raphson with SPICE3's limiting,
  gmin and source stepping, transient analysis with error-controlled time steps
  (trapezoidal, Gear-2, Backward Euler), and AC small-signal analysis. Linear algebra
  comes from [faer](https://github.com/sarah-quinones/faer-rs), with a sparse LU by
  default.
- **Reads LTspice-flavored SPICE.** `R C L K V I E G F H B D Q M S W X A` elements,
  `.op .dc .tran .ac .step .param .func .subckt .include .lib .ic .nodeset .options`,
  `POLY` sources, and PSpice's `VSWITCH`/`ISWITCH` forms, so vendor macromodels such as
  Texas Instruments' uA741 and LMx58B run unchanged.
- **Device models from their equations.** The SPICE3 diode, the Gummel-Poon bipolar
  transistor, the level-1 MOSFET, and switches with hysteresis.
- **Parameter sweeps and Monte Carlo.** `.step` of parameters, sources or model
  parameters, up to three nested, run in parallel on every core with the same results
  whatever the thread count. Monte Carlo uses the random functions of LTspice, ngspice
  and HSPICE, reproducibly and seeded.
- **Components without Rust.** Write a component as a TOML file: a list of parts with
  formula values, plus state variables and rules for memory. A 555, a relay, a
  thermistor, a potentiometer and 27 74HC logic ICs ship this way, each checked against
  its datasheet.
- **Digital logic by events.** 0, 1, X and Z, inertial delays, and joined to the analog
  circuit automatically wherever a logic pin meets an analog node.
- **Microcontrollers running real firmware:**
  - **ATmega328P**: cycle-accurate, with its timers, PWM, USART, SPI,
    TWI, ADC, comparator, EEPROM, watchdog and sleep modes. It runs Arduino sketches,
    which SimF compiles with arduino-cli, or `.hex` files.
  - **ESP32-C3**: an RV32IMC core, booting esp-hal programs that SimF builds from a Cargo project. Its GPIO, UARTs, USB Serial/JTAG, LED PWM,
    RMT, ADC, I2C (master and slave), SPI, DMA, timers, watchdogs and light sleep are
    modeled.
- **A window for beginners and engineers.** A schematic editor, one **Play** button
  that runs any circuit live, probes on the sheet, voltmeters and ammeters, an
  oscilloscope with a lab scope's front panel, a signal generator, a Serial monitor per
  chip, the Arduino Uno and ESP32-C3 DevKit boards, and a start page with examples.

## Quick start

Install Rust from <https://rustup.rs> (on Windows this also needs the Visual Studio C++
Build Tools). Then build and run a netlist:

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

Save results with `--raw out.raw` (LTspice's format, which LTspice opens as waveforms
or Bode plots) or `--csv out.csv`. `--stats` shows where the time went.

Open the window (it needs Rust 1.95; the engine alone builds on 1.88):

```sh
cargo run --release -p simf-gui
```

With arduino-cli installed, this one runs an Arduino sketch live. Press **Play** and
turn the potentiometer with the mouse wheel:

```sh
cargo run --release -p simf-gui -- examples/schematics/uno_pot_led.simf
```

The [beginner's guide](docs/src/gui.md#start-here) walks through a first circuit.

### A microcontroller in a netlist

```text
X1 ... atmega328p firmware="blink/blink.ino"
```

SimF compiles the sketch with arduino-cli. `simf build circuit.cir` writes each
program's `.hex` beside its source, for a real board. The ESP32-C3 takes an
ELF or a Cargo project. See [Microcontrollers](docs/src/microcontrollers.md).

### Monte Carlo

```text
* A divider of two 1 % resistors, 1,000 times
V1 in 0 1
R1 in out {mc(1k, 0.01)}
R2 out 0 {mc(1k, 0.01)}
.step param run 1 1000 1
.op
.end
```

The runs give the same values every time; `.options seed=N` draws another set.

## Tests

`cargo test` checks the results of
linear and diode circuits against their closed-form solutions, the shipped components
against their equations and datasheets, and the microcontrollers against their
datasheets, on their own and in circuits. Eight circuits need a vendor model that is not
in the repository; they are skipped until you
[download it](library/third-party/README.md). The Arduino and ESP32-C3 tests need
arduino-cli and Rust's `riscv32imc-unknown-none-elf` target.

```sh
cargo test --workspace
cargo xtask bench --quick     # the benchmarks, about 40 seconds
```

## Component libraries

1. **Built-in**: the engine's devices.
2. **Written for SimF**: the component files in `library/components/`, built into the
   program, and SPICE models such as `tests/models/opamp_boyle.lib`.
3. **Third-party**: vendor models. They are never shipped, because most vendor licences
   do not allow redistribution. Download them into `library/third-party/`; its
   [README](library/third-party/README.md) says where each one comes from.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/simf-core` | The engine: circuit model, MNA, solvers, analyses, ideal elements |
| `crates/simf-devices` | Semiconductor models and switches |
| `crates/simf-digital` | The event-driven digital engine and its analog bridges |
| `crates/simf-expr` | Expressions, user functions, random functions, automatic derivatives |
| `crates/simf-components` | Component files (TOML) |
| `crates/simf-netlist` | The SPICE netlist reader and runner |
| `crates/simf-mcu` | Microcontrollers in a circuit: the scheduler, firmware builds |
| `crates/simf-avr` | The ATmega328P emulator |
| `crates/simf-riscv` | The RISC-V core (RV32IMC) and ELF reader |
| `crates/simf-esp32c3` | The ESP32-C3 emulator |
| `crates/simf-schematic` | `.simf` schematic files |
| `crates/simf-gui` | The window (egui + wgpu) |
| `crates/simf-cli` | The `simf` command |
| `crates/simf-io` | `.raw` and CSV files |
| `crates/simf-bench` | Generated circuits and the benchmarks |
| `xtask` | Developer tasks (`cargo xtask --help`) |
| `tests/` | The circuits, sketches, models and ESP32-C3 programs the crates' tests run |
| `tools/` | The Docker image for arduino-cli, and the icons' script |
| `docs/` | The design documentation (mdBook) |

## Documentation

- [The window](docs/src/gui.md), with a beginner's guide
- [Writing components](docs/src/components.md)
- [Microcontrollers](docs/src/microcontrollers.md)
- [Differences from LTspice](docs/src/ltspice-compat.md)
- [Architecture](docs/src/architecture.md)
- [Performance](docs/src/performance.md)
- [Roadmap](docs/src/roadmap.md)

`mdbook serve docs` builds them as a book.

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## License

SimF is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version
3 of the License, or (at your option) any later version. See [LICENSE](LICENSE).
