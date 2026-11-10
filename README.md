# SimF

An open-source electronics simulator written in Rust, with its own simulation engine.

The goal is a mixed-signal simulator that can also run real microcontroller firmware
(AVR ATmega328P first, then ESP32-C3) alongside the analog circuit. It should make new
components easy to create, use every CPU core and, optionally, the GPU.

> **Status: early development.** Phase 1 (linear DC analysis) is done. SimF can solve DC
> operating points and DC sweeps of resistive circuits with independent and controlled
> sources. Capacitors, inductors and transient analysis come next. See the
> [roadmap](docs/src/roadmap.md).

## What works today

- Netlists in LTspice-flavored SPICE: `R`, `V`, `I`, `E`, `G`, `F`, `H`, `.op`, `.dc`,
  `.options`, SPICE number suffixes (`1k`, `4.7u`, `1Meg`...).
- Clear errors for common mistakes, with line numbers: floating nodes, loops of voltage
  sources, unknown control sources, duplicate names.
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

Save results with `--raw out.raw` (LTspice format) or `--csv out.csv`.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/simf-core` | The engine: circuit model, MNA equations, solvers, analyses, ideal elements |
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
