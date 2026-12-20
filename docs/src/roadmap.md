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
| 4 | Sparse LU (faer), structure-of-arrays devices, rayon; parallel `.step` and Monte Carlo; benchmarks | Benchmarks in CI; sweeps scale with core count | **Done** (benchmarks of generated circuits, `--stats`, a benchmark report in CI; a sparse LU, the default at every size, up to 99× faster on the largest benchmarks; `.step` of parameters, sources and model parameters, up to three nested, with the runs in parallel: 5.65× on 8 cores, the same results with any number of threads; Monte Carlo with LTspice's and ngspice's random functions, SimF's own counter-based generator, and a seed. Evaluating devices in parallel was measured at 1.03–1.11× on 8 threads, below the 1.2× it had to reach, and left out, together with structure-of-arrays devices; see [Performance](performance.md)) |
| 5 | Component system: expressions with automatic differentiation, B-sources, TOML components | Thermistor, potentiometer, 555 and relay built without Rust | **Done** (an expression language with automatic derivatives (reverse mode) and `.func`; `B` sources and `E`/`G` with `VALUE`/`TABLE`; PSpice's `VSWITCH`/`ISWITCH` and `RES` models, enough for TI's LMx58B; refined solves for badly scaled circuits; state variables and rules, with events located to 1e-9 of the run; component files in TOML, checked with file/line/key errors, with `simf components` and a [guide](components.md). The four shipped components meet their equations: the thermistor and potentiometer to 1e-9, the 555's astable and monostable times to 1e-5 of the exact values (0.2 % from the datasheet's ideal formulas), the relay's pull-in and drop-out times to 1e-5) |
| 6 | Event-driven digital engine, A↔D bridges | Logic, a ring oscillator and a PWM filter run | **Done** (the event-driven engine `simf-digital`: 0, 1, X and Z, inertial delays, ramps read at each load's threshold, gates, Schmitt triggers, flip-flops, tri-state buffers and truth tables, and the operating point, with an error naming a loop that has none; LTspice's `A` lines; the bridges to the analog circuit, with pin currents; DC sweeps that carry digital state, `uic` without an operating point, and AC. Digital parts in component files that follow their supply pins, with timing, thresholds and output resistances that are formulas of the supply; 27 74HC ICs (gates, Schmitt triggers, tri-state buffers, D and JK flip-flops, shift registers, a BCD to 7-segment decoder), each checked against its datasheet's typical values: delays within 1 % at 2, 4.5 and 6 V, levels within 0.1 %; see [Writing components](components.md#building-a-logic-ic)) |
| 7 | AVR ATmega328P emulator and co-simulation | Arduino sketches behave as the datasheet says | **Done** (every AVRe+ instruction with its cycle count; the scheduler that runs a program ahead of the solver and rolls it back; the chip in circuits: pin levels and thresholds over the supply, fuses, start-up, power-on reset, brown-out and RESET; firmware from Arduino sketches, `.cpp` or `.c` through arduino-cli, or a `.hex`, and `simf build`; the three timers with PWM, input capture, T0/T1 and Timer2's watch crystal; USART0, SPI and TWI; the ADC and the analog comparator; the EEPROM, the watchdog, the six sleep modes and PRR. The exit check: seven Arduino sketches (`tests/sketches`) give what the datasheet's arithmetic gives. Runs at about a third of real time (0.29–0.57 measured); see [Performance](performance.md#the-microcontroller-phase-7h)) |
| 8 | GUI with egui + wgpu: schematic editor, GPU waveform viewer, interactive parts | Arduino + LED + potentiometer circuit built and run in the GUI | **Done** (the `simf-gui` window, see [The window](gui.md): transients run in pieces with live inputs in the engine, the results unchanged bit for bit; `.simf` schematic files, which `simf` runs too, through the same netlist text; symbols in component files, a box symbol for the rest, and new parts: a red LED fitted to a datasheet's curve, a push button, a toggle switch and an Arduino Uno board; the editor (place, wire, label, move, rotate, mirror, copy, undo, a property pane checked as the netlist is); a waveform viewer of panes, cursors, AC and `.step` families that keeps ten 10-million-point signals under 16 ms a frame; runs from the window with progress, Stop, problems shown at their parts, `.op` values and probes; live runs paced to real time or slower, with knobs, buttons and switches worked by the pointer, glowing LEDs, a serial terminal, and firmware rebuilt when saved. The exit check: a test builds the circuit with the pointer and the keys, runs it live, and at three positions of the knob checks the ADC's code exactly, the PWM's duty to 1e-4 and the LED's current to 0.5 % against the datasheet's arithmetic (0.014 % in the recorded run), and the current to 0.2 % against the exported netlist (0.0008 % recorded)) |
| 9 | A window for beginners: a new look from the app's icon, one Play button that runs the circuit with no simulation command, probes that show their values on the schematic, and instruments (voltmeters, ammeters, an oscilloscope, a signal generator, a Serial monitor with a pane for each chip) | A test starts from an empty window, builds a circuit, presses Play, and checks a meter's reading and the oscilloscope's measurements against hand arithmetic | **Done** (a dark look from the icon in Atkinson Hyperlegible; **Play** runs any schematic live with no simulation command, Run for… and Advanced analysis beside it, and astable circuits start on their own; probes on the sheet with their values; DC and AC voltmeters and ammeters; an oscilloscope with a lab scope's front panel; a signal generator; a Serial monitor with a pane for each chip; friendly part names (`LED1`, `Uno1`, the netlist adding SPICE's letter); one message for a part's unconnected pins, with a Show button on each message; a start page with the recent files and built-in examples; a [beginner's guide](gui.md#start-here). The exit check: from the start page, a test builds a 5 V supply, 220 Ω, a red LED, a DC voltmeter and the scope, presses Play, and finds the meter's display at the LED's voltage solved by hand from its model (`1.83013 V`, its last digit) and the scope's channels averaging 5 V and the meter's reading within 1 µV) |
| 10 | ESP32-C3 (RISC-V) emulator | esp-hal examples run | |
| 11 | Optional GPU compute for batched simulations | Measured speedup with automatic CPU fallback | |

After the MVP: classic ESP32 (Xtensa), STM32 (Cortex-M), more AVRs, Verilog-A models
through OSDI, Fourier analysis, WASM component plugins, KiCad import, and a code editor
in the GUI for the firmware (until then the GUI opens the sketch in the system's editor
and rebuilds it when it is saved).

Also after the MVP, a phase of fixing wrong behavior and bugs that the earlier phases
found and left documented, so that they do not hold up the path to the MVP. Known so
far:

- **Small things Phase 9 left in the window.** The oscilloscope's channel tag
  "500 mV/div DC" is wider than its box. Changing a scope setting between two knob
  turns can leave an empty step in the live history. Two chips in one part share one
  Serial monitor pane. Show also selects a part whose name is the same as a pin label
  in the message. Shift+F5 does nothing until the window has been clicked once. Adding
  a saved file to the recent list has no test, because it goes through a file dialog.

Planned additions that do not belong to a phase yet:

- **A light theme** for the window. Phase 9's theme is dark, taken from the app's icon.

- **A stricter time-step control option.** By default SimF sizes transient steps with
  SPICE3's truncation-error rule. Where a current rises steeply (a rectifier diode
  turning on) that rule allows larger steps, and so larger local errors. An opt-in option will tighten the steps there; the
  default stays SPICE3's.
- **Subcircuit pin currents.** LTspice reports `Ix(x1:pin)`, the current into each pin
  of an instance. SimF flattens subcircuits and reports the devices inside instead.
- **`.save`**, to choose which signals are stored. Today every node and device inside
  every instance is reported.
- **`.lib file section`** (library files divided into sections). It is rejected with a
  clear message today.
- **A pseudo-transient fallback for DC.** When Newton, gmin stepping and source
  stepping all fail, LTspice (and ngspice's `optran`) find the operating point by
  running a transient from rest until it settles. TI's LMx58B model has operating
  points that only this finds (a follower into 100 Ω on 5 V, for example).
- **More small-signal analyses: `.noise`, `.tf` and `.ac list`.** Noise analysis,
  DC small-signal transfer functions, and AC sweeps over a list of frequencies. All
  three build on the linearization at the operating point that `.ac` already does. Today each is rejected
  with a message that it is not supported yet.
- **A model downloader.** A command that fetches a third-party model from its vendor
  for the user, respecting each vendor's licence and download limits. Until then
  `library/third-party/README.md` says where to get each file.
- **Evaluating devices in parallel.** Phase 4e evaluated the nonlinear devices on
  several threads in each Newton iteration and wrote the matrix on one. The
  1,000-stage inverter chain became only 1.03 to 1.11 times faster on 8 threads (see
  [Performance](performance.md#parallel-device-evaluation-phase-4e)), so it was left
  out. A second attempt needs more of each iteration in parallel. Possible ways:
  - Threads kept awake for the whole analysis, so that handing them work costs
    about a microsecond instead of 30.
  - The matrix written in parallel, each device into its own buffer, then summed in
    device order, so the results stay the same.
  - The devices' convergence tests and time-step estimates in parallel too.
  - Devices of one type stored together (structure of arrays).

  Factoring is still about 40 % to 50 % of the nonlinear transients. A faster or parallel
  factorization would gain more than any of these.
- **SimF's own results format.** Its own file extension, carrying what a `.raw` file
  cannot: the step values of each run of a `.step`, the simulation's log and
  warnings. The LTspice-format `.raw` stays as an export for other viewers, without
  the `.log` that LTspice's viewer needs to offer step selection.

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
