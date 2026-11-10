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
| `L1 a b 1m` (no `Rser`) | Series resistance of 1 mΩ. A 1 V source across it gives 1000 A in `.op`. | Same: `simf-netlist` adds `Rser=1m`. |
| `Rser=0` written explicitly | Ideal inductor | Ideal inductor |
| Inductor named in a `K` statement, no `Rser` | Ideal (no default resistance) | Same |
| V source across an ideal inductor, or ideal inductors in parallel | Error: "...paralleled making an over-defined circuit matrix", even with `uic` | `VoltageLoop` error, in every analysis |
| `Rpar`, `Cpar` | No hidden parallel elements: an ideal LC tank keeps its energy to 1e-5 over 100 cycles | No parallel elements (`Rpar`/`Cpar` are not supported yet) |
| Inductor with `Rser` | A conductance of 1e-9 S across it, included in `I(L)`, independent of `gmin` (1 V across `Rser=1` gives 1.000000001 A) | Left out: it changes results by about 1e-9 relative |

An ideal inductor is a short circuit at DC, so for the topology check it counts as a
voltage-defining element, like a voltage source. With a series resistance it counts as
a resistor.

## Nodes without a DC path to ground

| Situation | LTspice | SimF |
| --- | --- | --- |
| Node connected only through capacitors (series capacitors, a capacitor fed by a current source) | `WARNING: Node mid is floating.` Adds a fixed 1e-12 S (1 TΩ) to ground at that node, in every analysis. The `gmin` option does not change it. | Same shunt, and the same warning |
| Node connected only through current sources | `ERROR: Node b is floating...` but still solves with the 1e-12 S shunt (1 µA gives 1e6 V) | `FloatingNodes` error (SimF treats this as a netlist mistake) |
| Island of resistors not connected to ground | Silently solved, at 0 V | `FloatingNodes` error |

In every DC solve, including a transient's initial operating point, LTspice also puts
a conductance of C × 1e-12 S across each capacitor: in an RC circuit, `I(C1)` is
1e-17 A at 10 V instead of 0. This conductance decides the DC voltage of nodes that
only capacitors connect: 10 V across 1 F and 3 F in series gives exactly 2 V at the
midpoint. SimF copies this. LTspice does not use the conductance in transient steps.

## Sources

| Situation | LTspice | SimF |
| --- | --- | --- |
| `.op` with `PULSE(1 5 ...)` and no DC value | Uses the value at t = 0 (1 V) | Same |
| `.op` with `DC 2 PULSE(1 5 ...)` | Uses the DC value (2 V) | Same |
| Transient initial point with `DC 2 PULSE(1 5 ...)` | Uses the waveform at t = 0 (1 V) | Same |
| PULSE with fewer than 4 values | Error | Error |
| `PULSE(V1 V2 Td Tr)` | Rises to V2 and stays there | Same |
| Missing `Ton` | 0 | 0 |
| Missing `Tperiod` | A single pulse | Same |
| `Ncycles` | Number of pulses, then stays at V1 | Same |
| `Trise` or `Tfall` = 0 | Replaced by 10 % of `Ton` (100 µs for `Ton` = 1 ms, regardless of `Tperiod`, `tstep` or `tstop`) | Same |
| SIN before `Td` | `Voff + Vamp·sin(phase)` | Same |
| SIN after `Ncycles` | Stays at the value reached at the end of the last cycle | Same |
| SIN damping `Theta` and phase `Phi` (degrees) | `Voff + Vamp·e^(-(t-Td)·Theta)·sin(2π·f·(t-Td) + Phi)` | Same |
| EXP | Standard SPICE formula | Same |
| PWL before the first point / after the last | Holds the first / last value | Same |

## Initial conditions

| Situation | LTspice | SimF |
| --- | --- | --- |
| `.ic V(out)=2` without `uic` | The node is held at exactly 2 V while the initial operating point is computed, then released | Same (the node's equation is replaced by `V(out) = 2`) |
| Capacitor `ic=2` without `uic` | During the initial operating point the capacitor acts as a 2 V source with 1 mΩ in series (V(out) = 2.000003 V with 3 mA flowing). The transient then starts from exactly 2 V. | Same |
| Inductor `ic=1m` without `uic` | During the initial operating point the inductor acts as a 1 mA source with 1.0001e-5 S (about 100 kΩ) in parallel. The transient starts from exactly 1 mA. | Same |
| `uic` | Skips the operating point. Capacitors start at their `ic=`, or at the voltage given by `.ic`, or at 0. Inductors start at their `ic=` or 0. | Same |
| The t = 0 point under `uic` | Not a real solution: all zeros, and `I(V1)` holds the source voltage | The initial-condition vector: `.ic` node voltages and inductor `ic=` currents, 0 elsewhere. |

## Transient analysis

| Situation | LTspice | SimF |
| --- | --- | --- |
| `tstart` > 0 | Saves points from `tstart` on. In the `.raw` file the times are relative to `tstart`, and the header's `Offset:` line holds `tstart`. | Saves the points with t ≥ `tstart` at their absolute times. A step always ends exactly on `tstart`. `simf-io` adds `Offset` to the time axis when reading. |
| `.options method=trap` / `trapezoidal` | Trapezoidal | Trapezoidal |
| `.options method=modtrap` | LTspice's "modified trapezoidal" | Trapezoidal |
| `.options method=gear` | Gear | Gear-2 (second-order BDF) |
| `.options method=euler` | "Unknown integration method" | Backward Euler (a SimF extension) |
| Saved signals | `V(node)`, `I(device)` for R, C, L and sources, plus `L1:flux` (including the mutual flux of `K`); no signal for `K` | `V(node)` and `I(device)`. Flux is not reported. |
| First time step | `1e-5·tmax`, then doubling (5e-11 s for `tmax` = 5 µs) | Same |
| Ramp applied straight across a capacitor | The default trapezoidal rule rings: `I(C1)` alternates between 0 and 2·C·dV/dt on the ramp and by ±C·dV/dt after it, forever. With `method=modtrap`, `I(C1)` is right, but `I(V1)` still rings and no longer equals `-I(C1)`. | No ringing with the trapezoidal rule: the step after every corner uses Backward Euler |
