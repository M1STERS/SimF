# Roadmap

The project grows in phases. Each one ends with something that runs and an exit check
that proves it works, so problems in the engine are found before the GUI or the
microcontrollers depend on it.

| Phase | Scope | Exit check | Status |
| --- | --- | --- | --- |
| 0 | Workspace, CI, LTspice `.raw` reader | CI green; `.raw` files read correctly | **Done** |
| 1 | Linear DC core: MNA, dense LU, R/V/I/E/G/F/H, `.op`, `.dc`, netlist parser, CLI | DC circuits give their exact solutions; clear errors for floating nodes and source loops | **Done** |
| 2 | Transient: C, L, K; BE, trapezoidal, Gear-2; LTE timestep control; PULSE/SIN/PWL/EXP | RC, RL, RLC, LC tank match analytic results | **Done** (within 1e-4 of the closed forms) |
| 3 | Newton-Raphson with limiting, gmin and source stepping; diode, BJT, MOSFET L1, switches; `.model`, `.param`, `.subckt`; `.ac` | Rectifiers, a BJT amplifier, a CMOS inverter and a vendor op-amp model run | **Done** (Newton with limiting, gmin/source stepping, `.nodeset`; SPICE3 diode, switches, Gummel-Poon BJT, level-1 MOSFET; `.param` and expressions, `.subckt`/`X`, `.include`/`.lib`, `POLY` sources; `.ac` with `dec`, `oct` and `lin` sweeps; Texas Instruments' uA741 macromodel runs in `.op`, `.dc`, `.tran` and `.ac`) |
| 4 | Sparse LU (faer), structure-of-arrays devices, rayon; parallel `.step` and Monte Carlo; benchmarks | Benchmarks in CI; sweeps scale with core count | Next |
| 5 | Component system: expressions with automatic differentiation, B-sources, TOML components | Thermistor, potentiometer, 555 and relay built without Rust | |
| 6 | Event-driven digital engine, A↔D bridges | Logic, a ring oscillator and a PWM filter run | |
| 7 | AVR ATmega328P emulator and co-simulation | Arduino sketches behave as the datasheet says | |
| 8 | GUI with egui + wgpu: schematic editor, GPU waveform viewer, interactive parts | Arduino + LED + potentiometer circuit built and run in the GUI | |
| 9 | ESP32-C3 (RISC-V) emulator | esp-hal examples run | |
| 10 | Optional GPU compute for batched simulations | Measured speedup with automatic CPU fallback | |

After the MVP: classic ESP32 (Xtensa), STM32 (Cortex-M), more AVRs, Verilog-A models
through OSDI, Fourier analysis, WASM component plugins, KiCad import.

Planned additions that do not belong to a phase yet:

- **A stricter time-step control option.** By default SimF sizes transient steps with
  SPICE3's truncation-error rule. Where a current rises steeply (a rectifier diode
  turning on) that rule allows larger steps, and so larger local errors. An opt-in option will tighten the steps there; the
  default stays SPICE3's.
- **Transients with a maximum step below about 0.5 ps.** The first step is 1e-5 of
  the maximum step. At 1e-18 s a 100 fF capacitance looks like a 1e5 S conductance,
  and rounding in the source currents exceeds `abstol`, so Newton never converges
  ("time step too small"). Raising `abstol` works around it; the first step needs a
  floor tied to the circuit's time scale.
- **Subcircuit pin currents.** LTspice reports `Ix(x1:pin)`, the current into each pin
  of an instance. SimF flattens subcircuits and reports the devices inside instead.
- **`.save`**, to choose which signals are stored. Today every node and device inside
  every instance is reported.
- **`.lib file section`** (library files divided into sections) and **`.func`**
  (user-defined functions). Both are rejected with a clear message today.
- **Behavioral vendor models.** Many current vendor files, such as Texas Instruments'
  LM358 model, use `VALUE=` and `TABLE=` sources, `VSWITCH` models and resistor
  models. They need the behavioral sources of Phase 5.
- **More small-signal analyses: `.noise`, `.tf` and `.ac list`.** Noise analysis,
  DC small-signal transfer functions, and AC sweeps over a list of frequencies. All
  three build on the linearization at the operating point that `.ac` already does. Today each is rejected
  with a message that it is not supported yet.
- **A model downloader.** A command that fetches a third-party model from its vendor
  for the user, respecting each vendor's licence and download limits. Until then
  `library/third-party/README.md` says where to get each file.

## Decisions so far

- **Own engine, borrowed linear algebra.** SimF implements MNA, Newton-Raphson,
  integration and the device models itself. LU factorization comes from `faer`, behind
  the `LinearSolver` trait, so it can be replaced.
- **GUI:** native Rust with egui and wgpu.
- **Microcontrollers:** ATmega328P first, then ESP32-C3. The C3's RISC-V core is well
  documented, unlike the classic ESP32's Xtensa core.
- **GPU:** always used for rendering. Compute is opt-in and aimed at batched work such
  as Monte Carlo, because circuit simulation needs f64, which many GPUs run slowly and
  Metal does not support. The CPU path stays the reference.
- **License:** GPL-3.0-or-later.
- **Published models, no hidden defaults.** SimF follows the published
  device equations and SPICE3 practice. It reads LTspice-flavored netlist syntax, so
  the same file runs in both simulators, but it does not copy LTspice's hidden
  defaults: inductors are ideal unless `Rser` is given, `ic=`
  applies only with `uic`, waveform defaults are SPICE3's, and nodes without a DC path
  are an error rather than silently tied to ground. The
  differences are listed on [Differences from LTspice](ltspice-compat.md).
- **Three component libraries.** Built-in components (the engine's devices);
  components written for SimF by its users and developers; and third-party models
  published by component vendors. The first two ship with SimF. Third-party files are
  never added to the repository, because vendor licences differ and most do not allow
  redistribution: the user downloads them into `library/third-party/`, and the
  test circuits that need one are skipped until it is there.
- **Names are looked up where a subcircuit is defined.** A subcircuit sees its own
  parameters and models, those of the definition it is written inside, and the global
  ones, but not those of the circuit that uses it. A subcircuit therefore means the
  same wherever it is instantiated.
- **Where simulators disagree on an expression, SimF rejects it** instead of picking
  one reading: `^`, `&`, `|` and `!`, a condition that is neither 0 nor clearly true,
  and a negative number raised to a non-integer power.
- **The small-signal model is the DC model's derivative.** `.ac` takes its
  conductances from the Jacobian that each device stamps at the operating point, so
  the two cannot disagree. Devices add only their capacitances and AC stimuli.
- **Reactive state lives in the devices.** Each capacitor, inductor and coupling keeps
  the history of its charge or flux and updates it only when a time point is
  accepted, so rejected steps need no rollback and `load` stays read-only.
