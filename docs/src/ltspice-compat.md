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
| Capacitor `ic=` without `uic` | Used: during the initial operating point the capacitor is a source at that voltage with 1 mΩ in series, then the transient starts from exactly that voltage | Ignored, as in SPICE3, and the netlist layer warns. The transient starts from the operating point. |
| Inductor `ic=` (or `.ic I(L)=`) without `uic` | Used: a current source with 1.0001e-5 S in parallel during the operating point | Ignored, as in SPICE3, with a warning |
| The t = 0 point under `uic` | All zeros, with `I(V1)` holding the source voltage | The vector the transient starts from: `.ic` node voltages and inductor `ic=` currents, 0 elsewhere |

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

## Bipolar transistors

| Situation | LTspice | SimF |
| --- | --- | --- |
| Where gmin goes | Across each junction | Across each junction, as part of the base current. SPICE3f5 added `gmin·v` inside the ideal junction currents, so the transport current carried it to the collector (3.6 % of `Ic` at 26 pA); ngspice moved it too. |
| Thermal voltage | See [Diodes](#diodes) | |
| Junctions below `-5·N·Vt` | Not measurable at these currents | SPICE3: the current is `-IS`, with the chord as the slope |
| Charges in the step-size control | Unknown | Every charge, including the external base-collector charge that SPICE3 skips |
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
| Body-effect slope with the source junction forward biased | Unknown | The exact derivative. SPICE3's is approximate there; the solution is the same. |
| `LEVEL` other than 1, `VDMOS` models, `M=` | Supported | Rejected: not implemented yet |
| `ic=` on the transistor line | Supported | Rejected: use `.ic V(node)=` |
| Default `L` and `W` | Not measured | SPICE3's 100 µm |

## Waveforms

| Situation | LTspice | SimF (SPICE3) |
| --- | --- | --- |
| PULSE with fewer than 4 values | Error | `PULSE(V1 V2)` is enough |
| PULSE `Trise` or `Tfall` missing or 0 | 10 % of `Ton`. Without `Tfall` the pulse never falls. | The `.tran` step, or the maximum step when the step is 0 |
| PULSE `Ton` missing or 0 | 0 | `tstop` |
| PULSE `Tperiod` missing or 0 | A single pulse | A single pulse within the analysis (SPICE3's period is `tstop`) |
| Rise + width + fall longer than `Tperiod` | Not measured | Each cycle is cut off where the next starts, as in SPICE3 |
| SIN with fewer than 3 values, EXP with fewer than 6 | Not measured | SPICE3 defaults: SIN frequency `1/tstop`; EXP `Tau1` = `Tau2` = step, `Td2` = `Td1` + step |

## Integration and output

| Situation | LTspice | SimF |
| --- | --- | --- |
| `.options method=modtrap` | LTspice's own "modified trapezoidal" rule | The trapezoidal rule, with a warning |
| `.options method=gear` | Gear | Gear-2 (second-order BDF) |
| `.options method=euler` | "Unknown integration method" | Backward Euler (a SimF extension) |
| Ramp applied straight across a capacitor, default trapezoidal rule | Rings: `I(C1)` alternates between 0 and 2·C·dV/dt on the ramp and by ±C·dV/dt after it, forever. With `modtrap`, `I(C1)` is right but `I(V1)` still rings. | No ringing: the step after every corner uses Backward Euler |
| Saved signals | `V(node)`, `I(device)` for R, C, L and sources, plus `L1:flux` (including the mutual flux of `K`) | `V(node)` and `I(device)`; flux is not reported |
| `tstart` > 0 | The `.raw` times are relative to `tstart`, which goes in the header's `Offset:` line | Absolute times. `simf-io` adds `Offset` when reading. |
| Gate current after an input edge, default method (`modtrap`) | A constant current can remain after the edge; it is zero with `method=gear` | Zero with Gear-2. With the trapezoidal rule the charging current of a nonlinear charge can alternate around zero after an edge. |
| First point after a ramp corner, `method=gear` | Gear keeps its history across the corner: a capacitor current overshoots at the first point | One Backward-Euler step after every corner |
| Step size where a current rises steeply (a rectifier diode turning on) | Smaller steps than SPICE3's truncation-error rule allows | SPICE3's truncation-error rule (`CKTterr`) |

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
- Both start a transient with a step of `1e-5·tmax` and let it double. SimF has its
  own reason for this (see [Architecture](architecture.md)).
