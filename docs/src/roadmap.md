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
| 12 | Fixes: the wrong behavior and bugs the earlier phases found and left (see [Phase 12](#phase-12-fixes)) | Each known problem has a test that failed before its fix | **Done** |
| 13 | Speed: AC sweeps with fixed pivots, microcontrollers at real time in live runs | Measured against Phase 10's numbers | **Done** (on a laptop on its adaptor: an Uno that reads a pot and dims an LED plays live at 1.00 of real time, from 0.44–0.46, and an ESP32-C3 blinky with esp-hal's busy `Delay` at 1.00, from 0.08; `simf run` does 10 s of a blink sketch in 1.5 s; a 1000-run Monte Carlo `.ac` factors and solves 3.4 times faster; lockstep takes one time point an instruction; see [Performance](performance.md#microcontrollers-at-real-time-phase-13)) |
| 14 | A code editor in the window, with libraries | A sketch and a Cargo project written, given a library and run without leaving SimF | **Done** ([the Code tab](gui-code.md): an editor with colours, errors at their lines and new programs made from the part; Arduino libraries and crates found and added in the window; completion through clangd and rust-analyzer. The exit check: typing in a 2,000-line sketch at 7 to 12 ms a frame, a live run at 0.998 of real time while typing) |
| 15 | The ESP32-C3 completed: RMT, typing into every Serial port, GDMA, an I2C slave, ADC2 | The DevKit's RGB LED lights; the three esp-hal examples that cannot run today pass | **Done** (the RGB LED lights in the window from `esp-hal-smartled`; every Serial port takes typing, the native USB one too; six more of esp-hal's examples pass, fourteen with those of Phase 10; ADC2 converts and is warned of, as the real one does not work properly; on a laptop on its adaptor a program that redraws the RGB LED 50 times a second plays at 1.00 of real time, with [a small margin](performance.md#the-esp32-c3s-new-peripherals-phase-15)) |
| 16 | Wi-Fi, with a web view of the chip's page (it started with a measurement, as Phase 11 did) | A simulated chip serves a web page that the user works while the circuit runs | **Done** (an ESP32-C3's Wi-Fi programs, as an access point or a station, in a network SimF simulates; the chip's page in the system's browser, and on Windows inside the window; see [A chip's page](gui-live.md#a-chips-page). The exit check: on the start page's example, the page's button lights an LED with the current its values give (0.5 % allowed), the page shows three positions of a knob exactly, and 100 presses all count) |
| 17 | The engine completed: `.save`, pin currents, `.lib` sections, a DC fallback, `.noise`, `.tf`, `.ac list`, `.four`, its own results format | Each against a closed form | **Done** (each new analysis agrees with hand calculations or published formulas; TI's LMx58B follower into 100 Ω on 5 V finds an operating point; the circuits of `tests/circuits` give the same results as before to the last bit; see [Phase 17](#phase-17-the-engine-completed)) |
| 18 | The window polished: themes, and a cleaner interface | In the smallest window and in each theme, a test goes from the start page to a played circuit whose meter reads what hand arithmetic gives, with no text cut off, overlapping or hard to read | **Done** (five themes, and your own; the test passes in each; see [Phase 18](#phase-18-the-window-polished)) |
| 19 | More microcontrollers: the Arduino Nano and Mega 2560, then the classic ESP32 (Xtensa) | Each against its datasheet, and a board where there is one | **Done** (the Nano, the Mega and the ESP32 DevKit run, the last two compared with real boards; see [Phase 19](#phase-19-more-microcontrollers)) |
| 20 | The ecosystem: vendors' models as parts, more components (displays, motors, a servo, a keypad), KiCad import, pictures of a schematic | The parts against their datasheets; KiCad's nets the same before and after the import, pin by pin | **Done** (see [Phase 20](#phase-20-the-ecosystem)) |
| 21 | Real time: circuits with microcontrollers and with displays play as fast as real ones | Measured against Phase 20 and against strict runs: as fast as real time, as accurate as before | **Done** (see [Phase 21](#phase-21-real-time)) |
| 22 | More parts (sensors, displays, modules, semiconductors) and the first public release | Each part against its datasheet; the release installed and removed on a clean computer | **Done** (see [Components](components.md); version 0.1.1 was published on 2026-12-29) |
| 23 | The radio: Wi-Fi and Bluetooth on the ESP32 and the ESP32-C3, and Arduino sketches on the ESP32-C3 | Each radio example works from the outside: a web page, SimF's phone, a second board | **Done** (see [Phase 23](#phase-23-the-radio)) |
| 24 | Speed: circuits with displays on I2C, and motors driven by pulses, in real time | Measured against Phase 22, with the same results | |

## After the MVP

The MVP is version 0.1.0, Phases 0 to 10. The phases after it are ordered from the
highest priority to the lowest: first what gives wrong results, then what every user
meets in their first minutes, then the new features, then completeness, new chips and
the ecosystem. Each phase gets its own plan before it starts.

### Phase 12: fixes

The wrong behavior and bugs that the earlier phases found and documented, so that they
did not hold up the path to the MVP:

- **Small things Phase 9 left in the window.** Done (12d): the oscilloscope's channel
  tag fits its box; a scope setting changed between two knob turns leaves no empty step
  to undo; each chip of a part has a tab of its own in the Serial monitor; Show does not
  select a part named like a pin in the message; the window asks for the focus when it
  opens, so that Shift+F5 works before the first click (Windows may refuse it); and
  saving to the recent list has a test.
- **Two things Phase 10d1 left in the ESP32-C3.** Done (12c): the edge a store to the IO
  MUX makes by turning a pad's input or filter on or off is at the store's end, where
  every other pad change is. The speed of a microcontroller run in lockstep: Phase 13.
- **What Phase 10d2 left in the ESP32-C3.** Done (12c): a supply outside the datasheet's
  3.0 to 3.6 V is warned of once; the brown-out detector's interrupt is raised; a reset
  by EN, VDD or a watchdog during the ROM's `ets_delay_us` ends the delay there.
  Documented limits, as the TRM does not say enough: a brown-out reset acts at once,
  with a warning where RST_WAIT would make it wait (no clock is named for it), and
  USB_SERIAL_JTAG_CONF0's PAD_PULL_OVERRIDE is not modeled.
- **The ATmega328P's TWI at a repeated START.** Done (12b): addressed as a slave
  receiver, it pulled SCL low as soon as it saw a repeated START, with SCL still high,
  and then missed its address. It now holds SCL from the master's next falling edge,
  and a C3 reads a register of an ATmega with esp-hal's `write_read`.
- **What Phase 10f left in the window's ESP32-C3.** Done (15b): the Serial
  monitor did not type into the USB Serial/JTAG or UART1. Done (15a): the RMT
  was not modeled, so esp-hal's driver for the DevKit's RGB LED sent nothing, and the
  lamp's timings were the SK6812MINI's; they are now the board's SK68XXMINI-HS's. A program that waits with esp-hal's busy `Delay` ran at 0.08 of real time:
  Phase 13. Done (12d): Folder… picks a Cargo project's folder; the
  "first build downloads its crates" is told from the folder cargo really builds into;
  and rebuild on save watches the workspace's manifest and lock, and the config and
  toolchain files of the folders above.
- **What Phase 10g left in the ESP32-C3.** Done (15c–15e): three of esp-hal's examples
  needed what SimF did not model: GDMA (`embassy_spi`), an I2C slave (`peripheral/i2c`)
  and ADC2 (`qa-test`'s `embassy_adc`). The rest is done (12c): no warning for a byte read
  from SRAM1 through the instruction bus, which every esp-hal program with an interrupt
  does; the timer group's RC_SLOW calibration counts the crystal's edges, 4705 or 4706
  for 16 cycles, as a chip does; and tests for TXFIFO_EMPTY's threshold and for the
  AT_CMD detector starting afresh on a wake.

### Phase 13: speed

- **Faster `.ac` sweeps with fixed pivots on the CPU.** Done (13a): one pivot order,
  chosen at a run's first frequency and replayed at the others, each solution checked
  against its equations; a system that fails the check goes to the sparse solver.
  Factoring and solving take 3.4 times less on a Monte Carlo `.ac`.
- **Microcontrollers at real time in live runs.** Done (13c, 13d): plain instructions run
  back to back up to the next moment anything but the CPU can act. No loop is recognized
  or skipped: every instruction still runs. An ESP32-C3 set to 160 MHz whose program
  never sleeps still runs at about 0.65 of real time.
- **Lockstep microcontroller runs** (`Speculation::Off`). Done (13b): one solver time point
  an instruction, where there were up to five. It stays far slower than real time, as it
  must solve the circuit at each instruction.
- **An LED that stopped a run.** Done (13b): a model with a very small saturation
  current driven by a chip's pin ended in "time step too small"; the point after a jump
  now gets the iterations of an operating point.
- **The Serial monitor's baud.** Done (13e): it reads a chip's line at its own baud, so a
  wrong one shows garbage, as on a board; changed during a run, it holds at once both ways.
- **A live graph that lost its shape.** Done (after 13e): a PWM looked at while the run
  went on turned into triangles once the viewer's table had been thinned twice. Old
  points are now left out only where the lines do not need them, the stretch on the
  screen is spared, and what must be merged in a long run is drawn as a band.
- **Values that jumped up and down at rest.** Done (after 13e): the trapezoidal rule rang by
  some millivolts after an LED was lit, at every step for as long as nothing changed, and
  a graph of a steady voltage showed triangles. A step with Backward Euler takes it out.

### Phase 14: a code editor in the window

- **A code editor in the window** for the firmware, for users who want to write the
  program inside SimF. Done (14a, 14b): [the Code tab](gui-code.md), beside the Circuit
  tab, with errors at their lines, Play saving the code, and new programs made from the
  part. The external editor stays an option.
- **Libraries.** Done (14c, 14d): [the Libraries tab](gui-code.md#libraries) under the
  code. For a sketch, Arduino's library index through arduino-cli (search, install,
  update, remove, and `#include` the installed ones); for a Cargo project, crates added
  to its `Cargo.toml`.
- **Completion and hover.** Done (14e): [the names that may come next](gui-code.md#completion),
  from clangd for a sketch and, when asked for, rust-analyzer for a Cargo project.

### Phase 15: the ESP32-C3 completed

- **The RMT**, so esp-hal's driver lights the DevKit's RGB LED. Done (15a).
- **The Serial monitor typing into the USB Serial/JTAG and UART1.** Done (15b).
- **GDMA, an I2C slave and ADC2**, which three of esp-hal's examples need
  (`embassy_spi`, `peripheral/i2c`, `embassy_adc`). Done (15c–15e), and the examples
  pass; with the RMT's two and the DMA's memory copy, fourteen now do.

### Phase 16: Wi-Fi, with a web view

- **The radio.** esp-hal's Wi-Fi (`esp-radio`) runs Espressif's compiled driver on radio
  hardware no document describes. Two ways in were measured first: answering the driver's
  functions, as SimF answers the ROM's, and modeling the radio's registers. The first was
  chosen: it needs no guesses about the hardware, and the program's own network stack runs
  unchanged above it.
- **The network** is simulated too: nothing of the chip reaches the internet or this
  computer's own network.
- **The page** opens in the system's browser on every system, and inside the window on
  Windows. On macOS the same library could show it: nobody has tried. On Linux it needs
  WebKitGTK and GTK's event loop inside SimF's, and there is no way under Wayland.
- **Left for later**, each to be off unless the user turns it on: opening the page from a
  phone on the same network, and internet for the chip. No board was compared.

### Phase 17: the engine completed

Done:

- **A stricter time-step control**, `.options steps=strict`, for where a current rises
  steeply. The default stays SPICE3's (see
  [Integration and output](ltspice-compat.md#integration-and-output)).
- **`.save`**, to choose which signals are stored, and **subcircuit pin currents** with
  it: `.save Ix(X1:pin)`.
- **`.lib file section`** and `.endl`.
- **A pseudo-transient fallback for DC**, when Newton, gmin stepping and source stepping
  all fail (see [Newton-Raphson](architecture.md#newton-raphson)).
- **`.noise`, `.tf` and `.ac list`** (see
  [Transfer functions and noise](architecture.md#transfer-functions-and-noise)).
- **Fourier analysis**, `.four`.
- **SimF's own results file**, `.simr`: the runs of a `.step` with their values, the
  events, the warnings and the Fourier tables. The `.raw` files stay for other viewers.

Left out: tabs for `.noise` and `.tf` in the window's analysis dialog (they are typed as
text), `.four` in live runs, and noise from behavioral sources.

### Phase 18: the window polished

Done:

- **Themes**: four beside SimF's own, a light one among them, and any you make from them (see
  [Themes and appearance](gui-appearance.md)). SimF's own colours have not changed.
- **The sheet**: net labels keep clear of parts and pins, parts show their titles, an LED's
  light fades out around it, a knob has a slider, and a wire finds its way round what it
  would connect to.
- **The menus**, a list of every key (F1), and one set of rules for every dialog.
- **Panels** that can be hidden, an interface from 80 to 200 %, and a window that opens with
  the size and the panels the last one had.
- **The start page, the messages, the oscilloscope's panel and the graphs** tidied.

### Phase 19: more microcontrollers

- **The Arduino Nano**, with its chip's 32-pin package: A6 and A7. Done.
- **The ATmega2560 and the Arduino Mega 2560**, on the ATmega328P's core and peripherals.
  Done: checked against the datasheet, and with a sketch that measures itself, in SimF and
  on a real board.
- **The classic ESP32 (Xtensa)**, on its 30-pin DevKit, with Arduino sketches: both cores, the pins,
  the ADCs, the PWM, the UARTs, I2C, SPI, the RMT and the flash. Done: 114 instructions' results,
  and the buses' edges, compared with a real board's. Left out: Wi-Fi and Bluetooth, the analog
  outputs, touch, the pulse counter, I2S, MCPWM, CAN, sleep and the watchdogs (see [The ESP32](microcontrollers.md#the-esp32)).
- **Faster transients**, for the Mega's sake: fixed pivots in every analysis, and less work
  around each step. Done: the Mega and Uno example plays at about 0.8 of real time in the window, from 0.4
  (see [Performance](performance.md#fixed-pivots-in-every-analysis-and-less-work-around-each-step-phase-19)).
- **STM32 (Cortex-M)** was planned here as the last one. It may come later, in a phase of its own.

### Phase 20: the ecosystem

- **Vendors' models** (first planned for Phase 18, as a downloader). SimF says where a model is,
  your browser downloads it, and SimF checks it and makes it a part (see [Vendors'
  models](vendor-models.md)). SimF itself contacts no vendor: some forbid automatic downloads.
- **More components**: LEDs with a colour you choose, 7-segment and character displays (also with an
  I2C board), a keypad, DC motors, steppers and servos with their drivers, the LM35, the HC-SR04, a
  level converter and the 2N2222. A part that turns or lights shows it on the sheet.
- **KiCad import** (see [KiCad schematics](kicad.md)): in the window and as `simf import`. What
  SimF does not know is asked, and a drawing whose nets differ from KiCad's is refused. Buses are
  not read yet, and SimF does not write KiCad files.
- **Pictures of a schematic**, PNG or SVG (see [Exporting a
  picture](schematics.md#exporting-a-picture)).

Circuits with a microcontroller ran slower than real time with some of these parts, the character
displays above all. [Phase 21](#phase-21-real-time) was about that.

Left out of this phase, and maybe later: Verilog-A models through OSDI, component plugins in
WASM, and evaluating devices in parallel:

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

  When this was measured, factoring was about 40 % to 50 % of the nonlinear transients; Phase
  19's fixed pivots have made it cheaper since.

### Phase 21: real time

Circuits with a microcontroller play at real time, with no accuracy lost for it. Done: the five circuits
measured, among them an ESP32 with an LCD, which went at 0.02 of real time, keep to it on a laptop (see
[Performance](performance.md#real-time-phase-21)).

- **The circuit in independent parts**, each solved only while it moves, and **stored waveforms** played
  again after an edge like one before.
- **Chips stopped less often**, and faster by themselves: decoded blocks and waiting loops for the ESP32,
  longer stretches for the AVR.
- **Large parts** such as a multiplexed display start from what they did after the same edge.
- **A window that stays smooth** however slow the run is.

Not at real time yet: an ESP32-C3 whose program never sleeps, somewhat slower than real, and
larger circuits whose voltages all move.

### Phase 23: the radio

What a board's Wi-Fi and Bluetooth are used for most, played inside SimF: [Wi-Fi and Bluetooth](radio.md)
says how it is used and what a board does otherwise.

- **Wi-Fi on the ESP32**, with Arduino's own libraries, in the network Phase 16 made for the ESP32-C3.
- **Arduino sketches on the ESP32-C3**, beside its Rust programs.
- **Bluetooth Low Energy on both**, and a **Bluetooth serial line** on the ESP32, worked by SimF's phone in the
  window.
- **Boards that talk to each other**: ESP-NOW, Wi-Fi and Bluetooth between those of a circuit.
- **In the window**: a setup of Rust for the ESP32-C3, and a button to report a bug.

Left out, by choice: a connection to the Internet. The chips stay in SimF's own network. The ESP32's
Bluetooth controller was compared with a real one's answers; no ESP32-C3 board was at hand.

## Decisions so far

- **Own engine, borrowed linear algebra.** SimF implements MNA, Newton-Raphson,
  integration and the device models itself. LU factorization comes from `faer`, behind
  the `LinearSolver` trait, so it can be replaced.
- **GUI:** native Rust with egui and wgpu.
- **Microcontrollers:** ATmega328P first, then ESP32-C3, whose RISC-V core is well
  documented; the classic ESP32's Xtensa core came later (Phase 19).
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
  redistribution: the user downloads them. The test circuits that need one look for it in
  `library/third-party/`, and are skipped until it is there.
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
