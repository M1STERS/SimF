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
| 10 | ESP32-C3 (RISC-V) emulator | esp-hal examples run | **Done** (an RV32IMC core with the C3's CSRs, interrupts and PMP; the chip booting an ELF as the ROM and ESP-IDF's bootloader leave it, with SYSTIMER, the timer groups, the watchdogs, the interrupt matrix, its pins in the circuit, UART0/1, the USB Serial/JTAG, the LED PWM, ADC1, I2C0, SPI2 and light sleep; esp-hal programs built from a Cargo project; the DevKit board in the window with its Serial monitor tabs and lamps. The exit check: 8 of esp-hal 1.2.3's own examples, built from its tag with the published crates, work in circuits; and the start page's example plays in the window, its LED, IO4, UART0, BOOT and RST as they should be) |
| 11 | Optional GPU compute for batched simulations | Measured speedup with automatic CPU fallback | **Dropped** (2026-12-22, after a measurement: see [GPU compute, measured and dropped](performance.md#gpu-compute-measured-and-dropped-phase-11). The GPU solved a Monte Carlo `.ac`'s complex systems 2.0 times faster than the CPU, but a GPU's start-up of about 0.3 s ate the gain at 1000 runs, and the same fixed-pivot method on the CPU was faster than the GPU at every size. That CPU method moves to the phases after the MVP) |
| 12 | Fixes: the wrong behavior and bugs the earlier phases found and left (see [Phase 12](#phase-12-fixes)) | Each known problem has a test that failed before its fix | |
| 13 | Speed: AC sweeps with fixed pivots, microcontrollers at real time in live runs | Measured against Phase 10's numbers | |
| 14 | A code editor in the window, with libraries | A sketch and a Cargo project written, given a library and run without leaving SimF | |
| 15 | The ESP32-C3 completed: RMT, typing into every Serial port, GDMA, an I2C slave, ADC2 | The DevKit's RGB LED lights; the three esp-hal examples that cannot run today pass | |
| 16 | Wi-Fi and Bluetooth, with a web view of the chip's page (starts with a measurement, as Phase 11 did) | A simulated chip serves a web page that the user works while the circuit runs | |
| 17 | The engine completed: `.save`, pin currents, `.lib` sections, a DC fallback, `.noise`, `.tf`, `.ac list`, `.four`, its own results format | Each against a closed form | |
| 18 | The window polished: a light theme, the model downloader | | |
| 19 | More microcontrollers: more AVRs, then STM32 (Cortex-M), then the classic ESP32 (Xtensa) | Each against its datasheet | |
| 20 | The ecosystem: KiCad import, Verilog-A through OSDI, WASM component plugins, devices evaluated in parallel | | |

## After the MVP

The MVP is version 0.1.0, Phases 0 to 10. The phases after it are ordered from the
highest priority to the lowest: first what gives wrong results, then what every user
meets in their first minutes, then the new features, then completeness, new chips and
the ecosystem. Each phase gets its own plan before it starts.

### Phase 12: fixes

The wrong behavior and bugs that the earlier phases found and documented, so that they
did not hold up the path to the MVP:

- **Small things Phase 9 left in the window.** The oscilloscope's channel tag
  "500 mV/div DC" is wider than its box. Changing a scope setting between two knob
  turns can leave an empty step in the live history. Two chips in one part share one
  Serial monitor pane. Show also selects a part whose name is the same as a pin label
  in the message. Shift+F5 does nothing until the window has been clicked once. Adding
  a saved file to the recent list has no test, because it goes through a file dialog.
- **Two things Phase 10d1 left in the ESP32-C3.** A store to the IO MUX that turns a
  pad's input or filter on dates the edge it makes at the start of the storing
  instruction, about a cycle before the store's end, where every other pad change is.
  And a microcontroller run in lockstep (`Speculation::Off`) puts a solver time point
  at each instruction of a program that never waits, about 1300 times slower than real
  time for the C3 (66 s for 50 ms of a blink loop); the tests compare such a program
  with the chip run alone instead.
- **What Phase 10d2 left in the ESP32-C3.** A supply outside the datasheet's 3.0 to
  3.6 V is not warned of (the pins' values are the 3.3 V ones at every supply). The
  brown-out detector's RST_WAIT is not counted (its reset acts at once), its interrupt
  is warned of and not raised, and USB_SERIAL_JTAG_CONF0's PAD_PULL_OVERRIDE, whose
  meaning the TRM does not give, is not modeled. A reset by EN or VDD due while the ROM's
  `ets_delay_us` runs acts when the delay ends (SimF runs it in one step).
- **The ATmega328P's TWI at a repeated START.** Addressed as a slave receiver, it
  enters 0xA0 when it sees a repeated START and pulls SCL low at once, while SCL is
  still high; the master's next clock is then one pulse off and the slave misses its
  address. A real TWI holds SCL from the master's next falling edge. Found in 10e3
  with the C3's I2C master; its tests send the ATmega no repeated START.
- **What Phase 10f left in the window's ESP32-C3.** The Serial monitor does not type
  into the USB Serial/JTAG or UART1 (they only listen). The RMT is not modeled, so
  esp-hal's driver for the DevKit's RGB LED sends nothing and its lamp stays dark; the
  lamp's SK68XX timings are the SK6812MINI's, the board's SK68XXMINI-HS datasheet not
  found. A program that waits with esp-hal's busy `Delay` runs at 0.08 of real time
  (the loop is executed instruction by instruction; one waiting on embassy's timers
  runs at real time). Browse… picks only files, so a Cargo project's folder is typed in.
  The status line's "first build downloads its crates" is guessed from the project
  having no `target` folder, so a project built into another target folder (or a
  workspace member, whose `target` is at the workspace's root) is told so each time.
  Rebuild on save watches the project's own folder only: a `.cargo/config.toml` or a
  `Cargo.lock` in a parent folder, which cargo reads for a workspace member, is not
  watched.

- **What Phase 10g left in the ESP32-C3.** Three of esp-hal's examples need what SimF
  does not model: GDMA (`embassy_spi`), an I2C slave (`peripheral/i2c`) and ADC2
  (`qa-test`'s `embassy_adc`). Every esp-hal program with an interrupt gets the warning
  that it read a byte from SRAM1 through the instruction bus (its interrupt priority
  table; SimF reads it, as the chip does), which tells a beginner nothing they can act
  on. TXFIFO_EMPTY is set below its threshold as the TRM says; no program has checked
  that boundary, as esp-hal's showed RXFIFO_FULL's wrong. The timer group's RC_SLOW
  calibration always counts the whole XTAL cycles passed (esp-hal counts 4705 for
  4705.88, so a slept second lasts 1.0001875 s); a chip counts 4705 or 4706, 4706
  most often, so its slept second is nearer 0.999975 s: whether to count the
  fraction is open. That a wake from light sleep resets the AT_CMD detector has no
  test (it needs a program that sleeps with AT_CMD on).

### Phase 13: speed

- **Faster `.ac` sweeps with fixed pivots on the CPU.** The Phase 11 measurement found
  that factoring every frequency of an AC sweep with one pivot order, chosen once and
  checked for each system (as KLU's refactorization does), is 3.4 to 4.7 times faster
  than today's solver on a Monte Carlo `.ac`. A system whose pivots fail the check is
  solved as today.
- **Microcontrollers at real time in live runs.** A program that waits with esp-hal's
  busy `Delay` runs at 0.08 of real time, and an Arduino sketch at about a third (see
  [Performance](performance.md#the-microcontroller-phase-7h)). A loop that only polls a
  timer can be recognized and jumped to its end.
- **Lockstep microcontroller runs** (`Speculation::Off`), about 1300 times slower than
  real time for the C3 (see the Phase 10d1 item above).

### Phase 14: a code editor in the window

- **A code editor in the window** for the firmware, with its libraries (Arduino
  libraries for a sketch, crates for a Cargo project), for users who want to write the
  program inside SimF. Until then the window opens the sketch in the system's editor
  and rebuilds it when it is saved; the external editor stays an option.
- **Libraries:** for a sketch, Arduino's library index through arduino-cli (search,
  install, update, remove, and `#include` the installed ones); for a Cargo project,
  crates added to its `Cargo.toml`; from a panel in the window. Completion and hover
  (clangd, rust-analyzer) come after, as their own step.

### Phase 15: the ESP32-C3 completed

- **The RMT**, so esp-hal's driver lights the DevKit's RGB LED.
- **The Serial monitor typing into the USB Serial/JTAG and UART1.**
- **GDMA, an I2C slave and ADC2**, which three of esp-hal's examples need
  (`embassy_spi`, `peripheral/i2c`, `embassy_adc`).

### Phase 16: Wi-Fi and Bluetooth, with a web view

- **A web view of a simulated chip's web page.** A microcontroller with Wi-Fi or
  Bluetooth (an ESP32) often serves a web page or talks to a phone. The user should be
  able to work that page while the simulation runs, in a view next to the circuit.
  This needs the radio modeled as a network SimF provides, and a web view in the
  window.
- **The radio is the hard part.** esp-hal's Wi-Fi and BLE (`esp-radio`) run
  Espressif's closed binary blobs on radio hardware it does not document. The phase starts with a measurement
  of two ways in: SimF provides the network at the radio driver's boundary, as it
  provides the ROM's functions, with the firmware's own TCP/IP stack running unchanged
  above it; or SimF models enough of the radio's registers to run the blobs. The choice
  is made after it.
- **The view.** egui has no web view of its own; wry (WebView2, WKWebView, WebKitGTK)
  can be placed over a panel of the window as a child window, except on Wayland. SimF
  also serves the chip's port on `localhost`, so any browser can open the page.

### Phase 17: the engine completed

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
- **Fourier analysis** (`.four`).
- **SimF's own results format.** Its own file extension, carrying what a `.raw` file
  cannot: the step values of each run of a `.step`, the simulation's log and
  warnings. The LTspice-format `.raw` stays as an export for other viewers, without
  the `.log` that LTspice's viewer needs to offer step selection.

### Phase 18: the window polished

- **A light theme** for the window. Phase 9's theme is dark, taken from the app's icon.
- **A model downloader.** A command that fetches a third-party model from its vendor
  for the user, respecting each vendor's licence and download limits. Until then
  `library/third-party/README.md` says where to get each file.

### Phase 19: more microcontrollers

More AVRs first (the ATmega328P's core and peripherals reused), then STM32 (Cortex-M),
then the classic ESP32 (Xtensa), whose core is poorly documented.

### Phase 20: the ecosystem

- **KiCad import.**
- **Verilog-A models** through OSDI.
- **WASM component plugins.**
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

## Decisions so far

- **Own engine, borrowed linear algebra.** SimF implements MNA, Newton-Raphson,
  integration and the device models itself. LU factorization comes from `faer`, behind
  the `LinearSolver` trait, so it can be replaced.
- **GUI:** native Rust with egui and wgpu.
- **Microcontrollers:** ATmega328P first, then ESP32-C3. The C3's RISC-V core is well
  documented, unlike the classic ESP32's Xtensa core.
- **GPU: rendering only.** Compute on the GPU was planned as an opt-in for batched
  work such as Monte Carlo, measured in Phase 11, and dropped: circuit simulation needs
  f64, which consumer GPUs run at 1/16 to 1/64 of their f32 speed, the results must
  come back across the bus, and the CPU did the same batches faster with a better
  method.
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
