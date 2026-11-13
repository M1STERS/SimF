# SimF

An open-source electronics simulator written in Rust, with its own simulation engine.

The goal is a mixed-signal simulator that can also run real microcontroller firmware
(AVR ATmega328P first, then ESP32-C3) alongside the analog circuit. It should make new
components easy to create, use every CPU core and, optionally, the GPU. The models
follow the published equations and SPICE3 practice.

> **Status: early development.** Phases 1 (linear DC analysis), 2 (transient analysis)
> and 3 are done. Phase 3 added Newton-Raphson for nonlinear devices; diodes, bipolar
> transistors, MOSFETs and switches; parameters, subcircuits and included model files;
> and AC small-signal analysis. SimF solves DC operating points, DC sweeps, transients
> and frequency responses. Phase 4 (sparse LU, parallel sweeps) comes next. See the
> [roadmap](docs/src/roadmap.md).

## What works today

- Netlists in LTspice-flavored SPICE: `R`, `C`, `L` (with `Rser`), `K`, `V`, `I`, `E`,
  `G`, `F`, `H`, `D`, `Q`, `M`, `S`, `W`, `X`; `PULSE`, `SIN`, `EXP` and `PWL` sources;
  `.model` (`D`, `NPN`, `PNP`, `NMOS`, `PMOS`, `SW`, `CSW`), `.op`, `.dc`, `.tran`
  (with `uic`), `.ac`, `.ic`, `.nodeset`, `.options`; SPICE number suffixes (`1k`,
  `4.7u`, `1Meg`...).
- AC analysis: `.ac dec|oct|lin N fstart fstop`, with `AC magnitude [phase]` on `V`
  and `I` sources. The circuit is linearized at its operating point, with the
  small-signal capacitances of every diode and transistor.
- Parameters and expressions: `.param`, and `{expressions}` wherever a number goes,
  with arithmetic, `**`, comparisons, `?:`, `if` and the usual functions.
- Subcircuits: `.subckt` with default parameters, `X` instances that override them,
  subcircuits and `.model`s defined inside a subcircuit, nested to any depth.
- Model files: `.include` and `.lib file`, found next to the netlist or in the library
  folders given with `--lib`. UTF-8 and UTF-16 files are read.
- SPICE2 `POLY` controlled sources (`E`, `G`, `F`, `H`), which vendor macromodels use.
- The SPICE3 diode: saturation current, emission coefficient, series resistance,
  junction and diffusion capacitance, reverse breakdown.
- The Gummel-Poon bipolar transistor: Early effect, high injection, leakage currents,
  current-dependent base resistance, junction and diffusion charges.
- The level-1 MOSFET (Shichman-Hodges): body effect, channel-length modulation, bulk
  diodes, junction and overlap capacitances, Meyer's gate capacitance.
- Voltage- and current-controlled switches with hysteresis.
- Newton-Raphson with SPICE3's junction limiting, and gmin and source stepping when a
  DC solution does not converge on its own.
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

A netlist's `.include` and `.lib` files are looked up next to it. Give other folders
with `--lib <dir>`, which can be repeated:

```sh
cargo run --release -p simf-cli -- run amplifier.cir --lib library/third-party
```

## Component libraries

SimF has three kinds of component models:

1. **Built-in:** the devices of the engine (`simf-core` and `simf-devices`).
2. **Written for SimF** by its users and developers, such as the op-amp macromodel in
   `tests/models/opamp_boyle.lib`. These ship with SimF.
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
| `crates/simf-netlist` | SPICE netlist parser (parameters, subcircuits, included files) and runner |
| `crates/simf-io` | `.raw` (LTspice/ngspice) reader and writer, CSV output |
| `crates/simf-cli` | The `simf` command-line tool |
| `xtask` | Developer tasks |
| `tests/circuits` | Test circuits |
| `tests/models` | Model files written for SimF that test circuits include |
| `library/third-party` | Where you put vendor models you download (not in the repository) |
| `docs` | Design documentation (mdBook) |

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## License

SimF is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. See [LICENSE](LICENSE).
