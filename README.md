# SimF

An open-source electronics simulator written in Rust, with its own simulation engine.

The goal is a mixed-signal simulator that can also run real microcontroller firmware
(AVR ATmega328P first, then ESP32-C3) alongside the analog circuit. It should make new
components easy to create, use every CPU core and, optionally, the GPU. The models
follow the published equations and SPICE3 practice.

> **Status: early development.** Phases 1 (linear DC analysis) and 2 (transient
> analysis) are done, and Phases 3a and 3b (Newton-Raphson for nonlinear devices;
> diodes, bipolar transistors, MOSFETs and switches). SimF solves DC operating points,
> DC sweeps and transients. Subcircuits, parameters and AC analysis come next. See the
> [roadmap](docs/src/roadmap.md).

## What works today

- Netlists in LTspice-flavored SPICE: `R`, `C`, `L` (with `Rser`), `K`, `V`, `I`, `E`,
  `G`, `F`, `H`, `D`, `Q`, `M`, `S`, `W`; `PULSE`, `SIN`, `EXP` and `PWL` sources;
  `.model` (`D`, `NPN`, `PNP`, `NMOS`, `PMOS`, `SW`, `CSW`), `.op`, `.dc`, `.tran`
  (with `uic`), `.ic`, `.nodeset`, `.options`; SPICE number suffixes (`1k`, `4.7u`,
  `1Meg`...).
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
- Results printed to the terminal or saved as CSV or as LTspice-format `.raw` files.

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

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/simf-core` | The engine: circuit model, MNA equations, solvers, analyses, ideal elements |
| `crates/simf-devices` | Semiconductor models: SPICE3 diode, Gummel-Poon BJT, level-1 MOSFET, switches |
| `crates/simf-netlist` | SPICE netlist parser and runner |
| `crates/simf-io` | `.raw` (LTspice/ngspice) reader and writer, CSV output |
| `crates/simf-cli` | The `simf` command-line tool |
| `xtask` | Developer tasks |
| `tests/circuits` | Test circuits |
| `docs` | Design documentation (mdBook) |

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## License

SimF is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. See [LICENSE](LICENSE).
