# Differences from LTspice

SimF reads LTspice-flavored netlist syntax, so the same file runs in both simulators,
and it reads and writes LTspice's `.raw` files. Its models are its own: SimF follows the
published device equations and SPICE3 practice (the Berkeley SPICE3 manual, which
ngspice and PSpice also follow), and does not use LTspice's hidden defaults.

This page lists where a netlist written for LTspice behaves differently in SimF. Four
habits avoid most of the differences:

- give every inductor an explicit `Rser` (`Rser=0` for an ideal one);
- write every parameter of a waveform, so that no default is used;
- use `ic=` only together with `uic`;
- give every node a DC path to ground, or use `uic`.

A "—" in the LTspice column means that this page does not describe its behavior.

## Inductors

| Situation | LTspice | SimF |
| --- | --- | --- |
| `L1 a b 1m` without `Rser` | Adds a 1 mΩ series resistance, or none when a `K` statement couples the inductor. A 1 V source across it gives 1000 A in `.op`. | Ideal, as in SPICE3. An ideal inductor is a short at DC, so one across a voltage source, or two in parallel, is a `VoltageLoop` error (LTspice also rejects these when `Rser=0`). |
| Inductor with `Rser` | Adds 1e-9 S across the inductor, included in `I(L)` (1 V across `Rser=1` gives 1.000000001 A) | No parallel conductance |

## Nodes without a DC path to ground

| Situation | LTspice | SimF |
| --- | --- | --- |
| Node that only capacitors connect (series capacitors, a capacitor fed by a current source) | A warning. Adds 1e-12 S to ground at that node in every analysis, plus C × 1e-12 S across every capacitor at DC: 10 V across 1 F and 3 F in series gives 2 V at the midpoint. | `.op`, `.dc` and `.tran` without `uic` fail with a `NoDcPath` error naming the nodes. `.tran ... uic` runs, and charge is shared exactly (2.5 V at that midpoint). `.options rshunt=<ohms>` (from ngspice) puts a resistor from every node to ground. At DC a capacitor carries exactly 0 A. |
| Node reached only through current sources | Reports an error, but still solves with the 1e-12 S shunt (1 µA gives 1e6 V) | `FloatingNodes` error (or solved with `rshunt`) |
| Island of resistors not connected to ground | Silently solved at 0 V | `FloatingNodes` error (or solved with `rshunt`) |

## Initial conditions

| Situation | LTspice | SimF |
| --- | --- | --- |
| A transient of a circuit with no operating point (an astable, a free ring of inverters) | For a free ring, a fallback that runs an in-phase mode | Starts from power-on, as `uic` does, with a warning naming what kept changing (see [Architecture](architecture.md#transient-analysis)) |
| Capacitor `ic=` without `uic` | Used: during the initial operating point the capacitor is a source at that voltage with 1 mΩ in series, then the transient starts from exactly that voltage | Ignored, as in SPICE3, and the netlist layer warns. The transient starts from the operating point (a circuit with none starts from power-on, as with `uic`, and uses it). |
| Inductor `ic=` (or `.ic I(L)=`) without `uic` | Used: a current source with 1.0001e-5 S in parallel during the operating point | Ignored, as in SPICE3, with a warning (used by a start from power-on, as with `uic`) |
| The t = 0 point under `uic` (or a start from power-on) | All zeros, with `I(V1)` holding the source voltage | The vector the transient starts from: `.ic` node voltages and inductor `ic=` currents, 0 elsewhere |

## Diodes

| Situation | LTspice | SimF |
| --- | --- | --- |
| Thermal voltage at 27 °C | About a millionth larger than `k·T/q` with the SI-2019 constants, as with older CODATA values | `k·T/q` with the exact SI-2019 `k` and `q` at 300.15 K: 0.0258649258 V |
| Reverse bias below `-3·N·Vt` | The plain exponential, `-IS·(1 - e^(V/(N·Vt)))` | SPICE3's cubic approximation, `-IS·(1 + (3·N·Vt/(e·V))³)` |
| Breakdown (`BV`, `IBV`) | The same | SPICE3: the breakdown exponential is placed so the current at `-BV` is `IBV`, with `N·Vt` and area-scaled currents (as in ngspice) |
| Reported device current | The current at the device's last linearization (the iterate before the final solve) | The model's current at the final solution |
| PSpice/LTspice extensions (`Ikf`, `Isr`, `Nr`, `Nbv`, `Ron`, `Roff`, ...) | Supported | Rejected with an error: not SPICE3 diode parameters |
| Model name `D` without a `.model` line | LTspice's built-in default diode | SPICE3's default parameters |

## Switches

| Situation | LTspice | SimF (SPICE3) |
| --- | --- | --- |
| Sign of `I(S1)` | From the second node to the first: the opposite of its own `I(W1)` | From the first node to the second, for `S` and `W` |
| Conductance across a voltage-controlled switch | A hidden gmin (1e-12 S) in parallel with `S` switches, not with `W` | None |
| Negative `VH` | A smooth transition between `ROFF` and `RON` | Rejected: not a SPICE3 switch |
| `Lser`, `Vser`, `Ilimit`, `level` | Supported | Rejected |
| Instant of switching | Both switch at the first time point past a trip point; neither (nor SPICE3) places a time point at the crossing | Same |
| Trip points with `VH` > 0 | `VT ± VH` | `VT ± VH` |
| PSpice's `VSWITCH` and `ISWITCH` models | Read, with PSpice's resistance law: `R = exp(Lm + Lr·(1.5f − 2f³))` between `VOFF` and `VON` | The same law, with PSpice's defaults (`RON` 1, `ROFF` 1e6, `VON` 1, `VOFF` 0, `ION` 1 mA); no state, so `on` is an error |

## Bipolar transistors

| Situation | LTspice | SimF |
| --- | --- | --- |
| Where gmin goes | Across each junction | Across each junction, as part of the base current. SPICE3f5 added `gmin·v` inside the ideal junction currents, so the transport current carried it to the collector (3.6 % of `Ic` at 26 pA); ngspice moved it too. |
| Thermal voltage | See [Diodes](#diodes) | |
| Junctions below `-5·N·Vt` | — | SPICE3: the current is `-IS`, with the chord as the slope |
| Charges in the step-size control | — | Every charge, including the external base-collector charge that SPICE3 skips |
| `Is(Q1)` | Always reported | Always reported: the charging current of `CJS` |
| Excess phase `PTF` | Supported | Rejected when `TF` is not 0: not implemented yet |
| Quasi-saturation and other extensions (`Rco`, `Qco`, `Vo`, `Gamma`, `BVcbo`, `Nk`, ...) | Supported | Rejected: not SPICE3 Gummel-Poon parameters |
| `Vceo`, `Icrating`, `mfg` | Part information | Ignored |
| `ic=` on the transistor line | Supported | Rejected: use `.ic V(node)=` |

## MOSFETs

| Situation | LTspice | SimF |
| --- | --- | --- |
| Conductance from drain to source | A hidden gmin (1e-12 S) across the channel | None, as in SPICE3 |
| Bulk junction current | `IS·(e^(V/Vt) - 1)` | The same, with gmin across each junction. SPICE3f5 used `IS·V/Vt` in reverse bias (2.7 pA too much at -6 V) and had gmin only in the Jacobian. |
| Gate-channel capacitance with `TOX`, level 1 | Not SPICE3's Meyer model: a smaller gate capacitance in strong inversion and in depletion | SPICE3's Meyer model (Cox in total there), integrated as SPICE3 does |
| Body-effect slope with the source junction forward biased | — | The exact derivative. SPICE3's is approximate there; the solution is the same. |
| `LEVEL` other than 1, `VDMOS` models, `M=` | Supported | Rejected: not implemented yet |
| `ic=` on the transistor line | Supported | Rejected: use `.ic V(node)=` |
| Default `L` and `W` | — | SPICE3's 100 µm |

## Parameters and expressions

Expression syntax is not part of SPICE3, and simulators disagree on parts of it. SimF
accepts what LTspice, ngspice and PSpice read the same way and rejects the rest with a
message, so a netlist never means one thing in SimF and another elsewhere.

| Situation | LTspice | SimF |
| --- | --- | --- |
| `^` | Boolean XOR (a power in ngspice and PSpice) | Rejected; the message says to write `**` for a power |
| `&`, `\|`, `!` (also `&&`, `\|\|`) between comparisons, such as `V(a) > 1 \| V(b) > 1` | And, or and not | The same: a comparison is exactly 0 or 1, so every simulator agrees. `&` binds tighter than `\|`. |
| `&`, `\|`, `!` on other numbers | Booleans, converted from numbers in its own way (true above 0.5) | Rejected; the message asks for a comparison on each side |
| A condition that is neither 0 nor 1, as in `0.3 ? a : b` | True above 0.5, so 0.3 is false (most simulators take anything but 0 as true) | 0 is false and a value above 0.5 is true. Anything else is an error that asks for a comparison. |
| A negative number to a non-integer power, `(-2)**0.5` | 0 | An error: the result is not a real number |
| The constant `e` | Not defined ("No such parameter defined") | `pi` and `e` are constants; a parameter of the same name replaces them |
| `V(node)`, `I(device)` or `time` in a `.param` or `{...}` value | Not a parameter | Rejected: they can only be used in behavioral sources and components |
| `.func` | Supported | Supported. A function is found like a `.param`, and the names in its body are those where it is defined. Arguments hide parameters of the same name; random functions in its body draw at each call. |
| `u(x)` at `x` = 0 | 0, as PSpice's `stp` | 0, as LTspice and PSpice; SPICE3 and ngspice give 0.5. `stp` is the same function. |
| `uramp`, `pwrs`, `table(x, x1, y1, ...)` | Supported | Supported: `table` interpolates in straight lines and holds its end values; its points are numbers, with `x` values that do not decrease |
| `.global` | Supported | Rejected: not implemented yet. Node `0` is global. |

## Behavioral sources

| Situation | LTspice | SimF |
| --- | --- | --- |
| `B` with `V=` or `I=`; `E` and `G` with `VALUE=` or `TABLE {x} = (x1,y1) ...` | Supported | Supported. `TABLE` holds its end values outside its points, as LTspice's does. |
| `LAPLACE` and `FREQ` sources; other `B` parameters (`Rpar=`, `tripdv=`...) and the `R=` form | Supported | Rejected, naming the line: not implemented yet |
| A condition of `?:` or `if` that depends on the circuit and is not a comparison, such as `V(a) ? 1 : 2` | True above 0.5 | Rejected: it must be a comparison, which is exactly 0 or 1 |
| `I(R1)`, the current of a device without a branch current | — | An error: only voltage sources, inductors, `E`, `H` and `B` with `V=` have one |
| DC sweeps and transients at the default `reltol` (1e-3) | It predicts each new point from the previous ones and accepts the first Newton iterate that is within `reltol` of the prediction. A behavioral formula then keeps its linearization from the previous point, an error that grows with the square of the step. An `.op` at the same point gives the exact value. | Each point starts from the previous solution and Newton iterates until the formula's value is met |

## Monte Carlo functions

SimF reads the random functions of two families: LTspice's and those of ngspice and
HSPICE. They are told apart by their number of arguments. U is uniform in [−1, 1) and
N is standard normal (mean 0, σ 1):

| Function | Value | LTspice | ngspice, HSPICE |
| --- | --- | --- | --- |
| `flat(x)` | `x·U` | Yes | No |
| `gauss(x)` | `x·N` | Yes | No |
| `mc(x, tol)` | `x·(1 + tol·U)` | Yes | No |
| `aunif(nom, avar)` | `nom + avar·U` | No: an error | Yes |
| `unif(nom, rvar)` | `nom + nom·rvar·U` | No: an error | Yes |
| `limit(nom, avar)` | `nom + avar` or `nom − avar`, at random | No: an error | ngspice |
| `agauss(nom, avar, sig)` | `nom + avar/sig·N` | No: an error | Yes |
| `gauss(nom, rvar, sig)` | `nom + nom·rvar/sig·N` | No: an error | Yes |

The definitions come from LTspice's help and the ngspice manual (sections 2.11.5 and
18). `limit(x, lo, hi)`, with three arguments, clamps `x`, as in LTspice.

**When a value is drawn.** SimF does what the ngspice manual describes, and LTspice
behaves the same way:

- A `.param` holding a random function is drawn once per run, and its uses share the
  value.
- A random function written in an element's `{}` draws its own value.
- Each subcircuit instance draws its own parameters.
- Every run of a `.step` draws new values, even when the `.step` changes only a
  source.

Runs use LTspice's idiom, `.step param run 1 N 1`.

| Situation | LTspice | SimF |
| --- | --- | --- |
| The random numbers themselves | Its own generator | SimF's own (see [Architecture](architecture.md#random-numbers)): the same statistics, different values |
| `.options seed=N` | An error: LTspice has no seed option. Its numbers are the same in every run of the program. | Sets the seed, as ngspice's `option seed=N`. The default is 1, so reruns repeat, as in LTspice and ngspice. |
| ngspice's and HSPICE's functions | Errors | Supported |

## Subcircuits and files

| Situation | LTspice | SimF |
| --- | --- | --- |
| Saved signals of a subcircuit instance | Only `Ix(x1:pin)`, the current into each pin. Nodes and devices inside are not saved by default. | Every node and device inside, as `V(x1:node)` and `I(X1:R1)`. Pin currents on request: `.save Ix(X1:out)` reports the current into the pin, named `I(X1:out)`. |
| Where `.include` and `.lib` files are found | Next to the netlist, and in its own installation's library folders | Next to the file that names them, then in the folders given with `--lib`, then in your [models folder](vendor-models.md). SimF never looks in another simulator's folders. |
| `.lib file section` and `.endl` | Supported | Supported. A file divided into sections and included whole is an error that says how to choose one. |
| Newer vendor models, with behavioral sources, `VSWITCH` switches and resistor models (TI's LMx58B/LM2904B) | Read | Read |
| Resistor models: `.model name RES(R= TC1= TC2= TCE= T_ABS= T_MEASURED= T_REL_GLOBAL=)` and `Rname a b name value` | Read: `R` scales the value, and `TC1` applies from `T_ABS` to the nominal 27 °C | The value times `R` times PSpice's temperature factor, `1 + TC1·ΔT + TC2·ΔT²` or `1.01^(TCE·ΔT)`, at SimF's fixed 27 °C. `T_REL_LOCAL` (relative to an AKO model) is rejected. |
| Operating points of the LMx58B that Newton's method does not reach from scratch (a follower into 100 Ω on 5 V; a gain-11 stage near ground; two amplifiers saturated at once) | Found only by its pseudo-transient fallback | Found by its own pseudo-transient (see [Architecture](architecture.md#newton-raphson)). The follower into 100 Ω was the one that needed it; the other two converge without it with the values we tried. |
| `POLY` sources | The same | SPICE2's coefficient order |

## Waveforms

| Situation | LTspice | SimF (SPICE3) |
| --- | --- | --- |
| PULSE with fewer than 4 values | Error | `PULSE(V1 V2)` is enough |
| PULSE `Trise` or `Tfall` missing or 0 | 10 % of `Ton`. Without `Tfall` the pulse never falls. | The `.tran` step, or the maximum step when the step is 0 |
| PULSE `Ton` missing or 0 | 0 | `tstop` |
| PULSE `Tperiod` missing or 0 | A single pulse | A single pulse within the analysis (SPICE3's period is `tstop`) |
| Rise + width + fall longer than `Tperiod` | — | Each cycle is cut off where the next starts, as in SPICE3 |
| SIN with fewer than 3 values, EXP with fewer than 6 | — | SPICE3 defaults: SIN frequency `1/tstop`; EXP `Tau1` = `Tau2` = step, `Td2` = `Td1` + step |
| `SINE(...)`, LTspice's other name for `SIN(...)` | Accepted | Not yet: an error that names it |
| `uart("text" baud=…)`, text typed as a serial line | Not a waveform | A SimF extension, built as a PWL (see [Microcontrollers](microcontrollers.md#talking-to-the-chip)) |

## AC analysis

| Situation | LTspice | SimF (SPICE3) |
| --- | --- | --- |
| `AC` without a magnitude (`V1 in 0 AC`) | An error: "Expected DevParamVector here" | Magnitude 1, phase 0 |
| A `dec` or `oct` sweep whose stop is not a step, such as `.ac dec 2 1 50` | Appends the stop frequency: 5 points, the last at 50 Hz | Only the steps of the ratio: 4 points, the last at 31.6 Hz |
| The frequencies of a `dec` or `oct` sweep | Each is the previous one times the ratio, so rounding accumulates: 10.000000000000002 Hz one decade above 1 Hz | Each is computed from the start: `fstart·10^(k/N)`, or `fstart·2^(k/N)` for `oct` |
| `.ac list f1 f2 ...` | Supported | Supported; they run in rising order, each once, whatever the order written |
| Small-signal conductance of a junction | Uses its thermal voltage (see [Diodes](#diodes)) | `k·T/q` |
| An `S` switch that is off | Keeps the hidden 1e-12 S in parallel (see [Switches](#switches)) | `ROFF` alone |

## `.save`, `.noise`, `.tf` and `.four`

| Situation | LTspice | SimF |
| --- | --- | --- |
| A name in `.save` that matches nothing | — | An error that names the line; a pattern (`V(x1:*)`) that matches nothing is a warning |
| `.save V(a,b)` | — | An error: save `V(a)` and `V(b)` |
| `.save I(Q1)` | — | All the transistor's currents |
| `.save` inside a subcircuit | — | An error: write it at the top level, with the instance's name |
| `.save` with `.noise` or `.tf` | — | Not applied: they keep all their results |
| `.save` in the window | — | The window keeps every signal, so that any can be probed |
| Flicker noise of a level-1 MOSFET | — | `KF·Id^AF/(f·Cox·Leff²)` (see [Architecture](architecture.md#transfer-functions-and-noise)) |
| `inoise` where the gain is 0 | — | Infinite |
| `.four` in a live run (**Play**) | — | Ignored: a live run has no end |
| `.four` with few points in a cycle of the highest harmonic | — | A warning below 10 points |

## `.step`

SimF reads LTspice's `.step` syntax and runs the steps in the same order: the first
`.step` line changes fastest. A stepped parameter replaces a top-level `.param` of
the same name in both. The values of a step follow SimF's own sweeps:

| Situation | LTspice | SimF |
| --- | --- | --- |
| A linear step whose increment does not reach the stop value, such as `.step param x 1 2 0.3` | Appends the stop value: 1, 1.3, 1.6, 1.9 and 2 | The rule of `.dc`: 1, 1.3, 1.6 and 1.9; the stop value only when it is a step |
| A downward step, such as `.step param x 3 1 -1` | Runs the values in increasing order: 1, 2, 3 | Runs them in the order written: 3, 2, 1 |
| A `dec` or `oct` step whose stop is not a step | — | Only the steps of the ratio, as `.ac` (see [AC analysis](#ac-analysis)) |
| `.step temp` | Steps the temperature | An error: SimF does not model temperature yet |
| A stepped source with a waveform, or the source a `.dc` sweeps | — | An error |
| A `.step` inside a subcircuit | — | An error |

Both write the runs one after another into one stepped `.raw` plot, and LTspice's
viewer opens SimF's file as it opens its own. In a stepped operating point, both put
the first stepped quantity in the plot's first column and make runs of the other
steps.

LTspice also lists each run's step values in a `.log` file next to the `.raw`, and
its viewer offers "Select Steps" only when that file is there. Opened on its own, a
stepped `.raw` shows every run at once, whether LTspice or SimF wrote it. SimF does
not write LTspice's `.log`; `simf run` prints the step values with each run, and SimF's
own results file (`simf run --simr out.simr`) carries them.

## Integration and output

| Situation | LTspice | SimF |
| --- | --- | --- |
| `.options parts=off` | Not an option of LTspice's | Solves every time point of a transient for the whole circuit at once, instead of for its [independent parts](architecture.md#independent-parts). Slower; for comparing (a SimF extension) |
| `.options waveforms=off` | Not an option of LTspice's | Takes common time steps for the whole circuit throughout, instead of using the waveforms of its parts again ([stored waveforms](architecture.md#stored-waveforms)). Slower where chips move the same wires again and again; for comparing (a SimF extension) |
| `.options method=modtrap` | LTspice's own "modified trapezoidal" rule | The trapezoidal rule, with a warning |
| `.options method=gear` | Gear | Gear-2 (second-order BDF) |
| `.options method=euler` | "Unknown integration method" | Backward Euler (a SimF extension) |
| Ramp applied straight across a capacitor, default trapezoidal rule | Rings: `I(C1)` alternates between 0 and 2·C·dV/dt on the ramp and by ±C·dV/dt after it, forever. With `modtrap`, `I(C1)` is right but `I(V1)` still rings. | No ringing: the step after every corner uses Backward Euler |
| Saved signals | `V(node)`, `I(device)` for R, C, L and sources, plus `L1:flux` (including the mutual flux of `K`) | `V(node)` and `I(device)`; flux is not reported |
| `tstart` > 0 | The `.raw` times are relative to `tstart`, which goes in the header's `Offset:` line | Absolute times. `simf-io` adds `Offset` when reading. |
| Gate current after an input edge, default method (`modtrap`) | A constant current can remain after the edge; it is zero with `method=gear` | Zero with Gear-2. With the trapezoidal rule the charging current of a nonlinear charge can alternate around zero after an edge. |
| First point after a ramp corner, `method=gear` | Gear keeps its history across the corner: a capacitor current overshoots at the first point | One Backward-Euler step after every corner |
| The first time step | `1e-5·tmax`, then doubling | SPICE3's: `min(tstop/100, tstep)/10`, at most `tmax`, a tenth of `tstop/50` and of the gap to the first breakpoint, divided by 10 (see [Architecture](architecture.md#transient-analysis)) |
| Step size where a current rises steeply (a rectifier diode turning on) | Smaller steps than SPICE3's truncation-error rule allows | SPICE3's truncation-error rule (`CKTterr`). `.options steps=strict` takes smaller steps there (below). |

`.options steps=strict` is SimF's own option. On six circuits, the largest error against
a run with a much smaller `reltol`, as a fraction of the signal's peak, and the points:

| Circuit | Default | `steps=strict` |
| --- | --- | --- |
| Half-wave rectifier | 0.343, 71 points | 0.017, 240 points |
| Diode turning on | 0.189, 69 points | 0.037, 91 points |
| Full-wave rectifier | 0.443, 74 points | 0.025, 320 points |
| BJT switch | 0.210, 130 points | 0.024, 294 points |
| Diode reverse recovery | 0.336, 118 points | 0.136, 213 points |
| CMOS inverter | 0.507, 122 points | 0.426, 140 points |

The largest errors are at steep edges, where a small shift in time is a large difference
in value. The option helps rectifiers most and the inverter little; a smaller `tmax` or
`reltol` remains the way to more accuracy everywhere.

## Digital parts (`A` devices)

LTspice's digital parts are its proprietary `A` devices. SimF reads their netlist
lines into its own event-driven engine (see
[Architecture](architecture.md#digital-engine)), joined to the analog circuit by
bridges (see [Architecture](architecture.md#analogdigital-bridges)).

| Situation | LTspice | SimF |
| --- | --- | --- |
| `Annn n1 ... n8 model`: inputs 1–5, /Q 6, Q 7, common 8; a pin tied to the common is unused | Documented | The same. An input on a 0 V source, a node other than the common, is a used input that is false |
| The models `INV`, `NAND`, `NOR`, `XNOR`, `SCHMTBUF`, `SCHMTINV` | Names of symbols, not models: a netlist that uses them is an error ("Expected valid special function name") | Rejected, naming the model and pin to use: `BUF`, `AND`, `OR`, `XOR` or `SCHMITT`, with the output on pin 6 (or 7) |
| `DFLOP` pin 2; `SRFLOP` pins 3–5; `SCHMITT` pins 2–5 | Not documented | Must be tied to the common: anything else is an error |
| `COUNTER`, `PHASEDET` | Not documented | Rejected: matching them would mean copying undocumented behavior |
| `VARISTOR`, `MODULATE`, the `OTA` family, `DIFFSCHMITT` | Analog special functions | Rejected: not supported yet |
| `SCHMITT` without `Vt` or `Vh` | Not documented: trips at (Vhigh+Vlow)/2 ± 2.5 % of Vhigh−Vlow | The same defaults |
| `Vt` or `Vh` on a gate, `Ref` on a `SCHMITT` | Not documented | Rejected: each belongs to the other |
| `Trise`/`Tfall` together with `Tau` | "Not both", per its documentation | Rejected |
| `tripdt` | The largest time step across a change | Accepted with no effect: SimF finds the time of every change |
| `ic=1` on `DFLOP` or `SRFLOP` | Not LTspice's | SimF's own: the flip-flop starts with Q high (both start low otherwise, as in LTspice) |
| A free ring of inverters | Its operating point fails, a pseudo-transient fallback ends with every node equal, and the ring switches in phase (20 ns instead of 60 ns for three stages of 10 ns) | A transient starts it from power-on, as `uic` does, with a warning naming the loop: every output starts low and the ring runs in phase, as LTspice's fallback does (`.op` is an error naming the loop); with `.ic` on one node it runs with its period of 6 `Td` |
| When an input crosses its threshold | Noticed at a time step, so a change starts up to about a step early or late, and a vertical edge (`Trise=0`) is drawn across one step: edges are up to 1.5 steps from their exact time | Located to 1e-9 of `tstop`, and the change starts exactly `Td` later. The point at a change is followed by a very short step, so a jump is drawn vertical |
| A change `Td` after a clock edge, or where a slow input crosses | LTspice's steps are short only near a source's corners, so away from them a change comes up to a whole `tmax` late, and parts that read each other add their lags | Exact |
| The end of a ramp | Linear to about 95 % of the way, then an exponential approach to the level, with a time constant of a twentieth to a thirtieth of the ramp | A straight line to the level |
| PRE and CLR both high | Not documented: the flip-flop holds, so whichever came first wins, and releasing one lets the other act | The same |
| A `DFLOP` or `SRFLOP` at the operating point | Sits at Q low whatever its inputs, even with `Td=0`: PRE or S held high is ignored there, and acts only at t = 0+ of a transient, `Td` later | Keeps its state too (no clock edge happens at an operating point), but PRE, CLR, S and R act there, as they do on a real part |
| Digital parts in a `.dc` sweep | A part with `Td` above 0, even 1 ps, never changes after the first point: a buffer's output stays where it was while its input sweeps across its threshold. With `Td=0`, a flip-flop has no memory: a `DFLOP`'s Q follows D while CLK is high and falls when CLK falls back, an `SRFLOP`'s Q is S while R is low. A Schmitt trigger keeps its state from point to point | Each point is reached from the one before: every part follows its inputs whatever its `Td`, a Schmitt trigger keeps its state, and a clock that rose since the last point clocks D, while a falling one does nothing |
| CLK high at t = 0 of a transient | Not an edge, unless `uic`, where every node starts at 0 V and so the clock rises at t = 0+ | The same: with `uic` (or a start from power-on) nothing settles; the watches read the initial conditions and every output starts low |
| An AC analysis | No signal passes through a gate; its output is its level behind its output resistance | The same: each output is its conductance at the operating point (`Rhigh` or `Rlow`) to the common, with `Cout` across |
| Gates with more than 5 inputs | An `A` line has room for 5 | `A` lines: the same. Gates in component files take up to 8 (the `74hc30` has 8) |
| Pin currents | `I1`, `I2`, `I6`, `I7` and `I8` of every A device, whichever pins it uses (never `I3` to `I5`), flowing into the pin. | The same names and sign, only where a current can flow: `I7` and `I6` of an output on an analog node, `Cout` included, and `I8` of its part, which carries what the outputs give out. Inputs take none; an output on a digital net drives nothing |

### 74HC parts

LTspice ships no 74HC models: its digital library is the `A` devices. SimF's
74HC parts are component files (see
[Writing components](components.md#building-a-logic-ic)) built from their datasheets'
typical values, which follow their supply pins as a CMOS IC does; an `A` device has
fixed levels and no supply. The tests check each part against its datasheet.

## What is the same

- A waveform source in `.op` uses its DC value if one is given, and its value at t = 0
  otherwise. The operating point that starts a transient always uses the value at
  t = 0.
- `.ic V(node)=` without `uic` holds the node at exactly that voltage during the
  initial operating point, then releases it.
- Under `uic`, capacitors start at their `ic=`, else at the voltage the `.ic` node
  voltages give them, else at 0; inductors at their `ic=`, else at 0.
- An ideal LC tank keeps its energy: neither simulator hides parallel elements on L or C.
- `Ncycles` on PULSE and SIN (LTspice syntax): after the last pulse the value is `V1`.
  After the last sine cycle it holds the value it had at the end of that cycle.
- SIN before `Td` is `Voff + Vamp·sin(Phi)`, and after it
  `Voff + Vamp·e^(-(t-Td)·Theta)·sin(2π·f·(t-Td) + Phi)`. EXP follows the SPICE
  formula. PWL holds its first value before the first point and its last value after
  the last point.
- A sign binds tighter than `**`: `-2**2` is 4, and `-(2**2)` is -4. ngspice reads it
  the same way. `**` groups from the right: `2**3**2` is 2⁹.
- Parameters can be used before the `.param` line that defines them.
- Names are looked up where a subcircuit is defined, not where it is used. A
  subcircuit defined at the top level does not see the parameters of the subcircuit
  that instantiates it (LTspice reports an undefined parameter, as SimF does), and
  when both define a name it gets the global one. A subcircuit defined inside another
  sees that one's parameters.
- A value on the `X` line replaces a `.param` of the same name in the subcircuit's
  body, as well as a default on the `.subckt` line.
- A model file that ends with a DOS end-of-file character (Ctrl-Z) is read up to it.
- In `.ac`, a source without an `AC` value is zero: a voltage source is a short
  circuit and a current source an open circuit. A switch keeps the state it has at
  the operating point.
- The `.raw` file of an `.ac` analysis has the flags `complex forward log` for `dec`
  and `oct` sweeps, and `linear` in place of `log` for `lin`. Every value, the
  frequency included, is a pair of f64, and the frequency's imaginary part is 0.
  LTspice adds the `double` flag when `numdgt` is above 7, but the values are f64
  either way. SimF writes the same layout, without `double`.
