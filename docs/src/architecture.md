# Architecture

## Crates

```text
        simf-gui (planned)            simf-cli
                  \                    /
        simf-netlist · simf-components (planned)
                            |
                        simf-core
          /             |              \             \
  simf-devices     simf-digital     simf-mcu      simf-gpu
   (planned)        (planned)       (planned)     (planned)

  simf-io (.raw, CSV)
```

- **simf-core**: the engine. It must not depend on file formats or user interfaces.
- **simf-netlist**: turns SPICE text into a `Circuit` and runs its analyses.
- **simf-io**: waveform file formats.
- **simf-cli**: the `simf` command.

## Modified Nodal Analysis

The engine writes the circuit as a linear system `A·x = b` (Modified Nodal Analysis):

- every node except ground has an unknown voltage and a KCL equation (sum of currents
  leaving the node = 0);
- every element that imposes a voltage (voltage sources, the E and H controlled
  sources, and inductors) adds a branch-current unknown and the equation that defines
  its voltage.

Nonlinear devices are linearized around the current guess, and Newton-Raphson repeats
the solve until the solution stops changing (SPICE's `reltol`/`vntol`/`abstol` test).
Linear circuits need a single solve.

## Devices and matrix slots

Every element implements the `Device` trait:

1. `branch_count()` says how many branch-current unknowns it needs.
2. `setup()` runs once. The device reserves the matrix entries it will write and gets
   back `Slot` handles. Entries in the ground row or column become `Slot::NONE`, and
   writes to them are ignored, so devices never special-case ground.
3. `load()` runs on every Newton iteration and adds the device's values to its slots
   and to the right-hand side. It takes `&self`, so loads can later run in parallel.
   The `LoadContext` says what is being solved (`Mode::Dc`, `Mode::TransientOp` for
   the operating point that starts a transient, or `Mode::Transient`), the time, and
   in a transient step the integration formula.

Devices with memory also implement the transient hooks:

- `accept()` commits a time point: capacitors, inductors and couplings update the
  history of their charge or flux here, and only here. A rejected step therefore
  needs no rollback.
- `truncation_step()` returns the largest next step that keeps the device's local
  truncation error within tolerance.
- `next_breakpoint()` reports the next corner of a source waveform.
- `apply_initial_conditions()` writes `ic=` values into the unknowns before a
  transient starts.

Because the set of slots is fixed after setup, the matrix sparsity pattern never
changes. A sparse solver can therefore analyze the pattern once and only refactor the
numbers on each iteration.

## Linear solvers

Analyses only see the `LinearSolver` trait (`analyze`, `factor`, `solve`). Today it is
implemented by `DenseLu` (faer's partial-pivoting LU), which is simple and robust for
small circuits. A sparse LU will plug in behind the same trait for large circuits.

A pivot that is tiny compared to the largest matrix entry is reported as a singular
matrix and names the unknown where it happened.

## Topology checks

Before any matrix is built, devices report how they connect their nodes (`DcEdge`):

- `Conductive`: a finite-impedance path (resistor, inductor with series resistance).
- `VoltageDefined`: a fixed voltage (voltage source, E, H, and an ideal inductor,
  which is a short circuit at DC).
- `Capacitive`: open at DC, but a path during a transient (capacitor).

Union-find passes then catch the most common netlist mistakes with a clear message:

- **Floating nodes:** nodes with no path to ground at all, not even through
  capacitors (for example nodes driven only by current sources).
- **Voltage-source loops:** a voltage-defining element that connects two nodes already
  tied together by other voltage-defining elements. Ideal inductors in parallel, or an
  ideal inductor across a voltage source, are such loops: their DC current is
  undefined.

Nodes that reach ground only through capacitors (the middle of two series
capacitors, a capacitor fed by a current source) have no DC solution. The circuit is
still accepted, because a transient with `uic` needs no DC solution, but `.op`, `.dc`
and `.tran` without `uic` fail with `NoDcPath`, naming the nodes. Nothing is added to
the circuit behind the user's back. To get a DC solution anyway, the netlist can add a
resistor, or set `.options rshunt=<ohms>` (as in ngspice), which puts that resistor
from every node to ground in every analysis.

## Transient analysis

`Simulator::transient` follows SPICE:

1. **Initial point.** A DC solution in `Mode::TransientOp`: sources take their
   waveform's value at t = 0, and nodes named in `.ic` are held exactly at their
   values (their equation is replaced). With `uic` this solve is skipped and the
   transient starts from the initial conditions: `.ic` node voltages, and the `ic=`
   of capacitors and inductors, 0 elsewhere. As in SPICE3, `ic=` applies only with
   `uic`; without it the netlist layer warns that it is ignored.
2. **Companion models.** Each capacitor charge and inductor flux is integrated with
   the trapezoidal rule (default), Gear-2 or Backward Euler. Every method writes the
   derivative at the new point as `a0·q + rest`, so a capacitor becomes a conductance
   `a0·C` plus a current source, and an inductor's branch equation gains `-a0·L` on
   its diagonal. A `K` coupling integrates the mutual fluxes `M·I` separately, which is
   exact because the formulas are linear. The matrix pattern never changes.
3. **Step control.** After each solve, every reactive device estimates its local
   truncation error from divided differences of its history (SPICE's `CKTterr`). A
   step whose estimate asks for less than 90 % of it is rejected and redone; otherwise
   the next step is the estimate, at most twice the last step and at most `tmax`. The
   first step has no history, so its error cannot be estimated and it is accepted
   unchecked. It is therefore tiny, `1e-5·tmax`, which makes that unchecked error
   negligible; doubling reaches `tmax` in about 17 steps. It also resolves jumps right
   after t = 0, such as source nodes that start at 0 under `uic`.
4. **Breakpoints.** Steps end exactly on every source corner, on `tstart` and on
   `tstop`. The step after a breakpoint uses Backward Euler and is at most a tenth of
   the previous step and of the gap to the next breakpoint. That one damped step is what
   stops the trapezoidal rule from ringing after a corner: without it, a ramp applied
   across a capacitor leaves a current that alternates between ±C·dV/dt forever.
   
5. **Output.** Every accepted point from `tstart` on is saved; nothing is
   interpolated onto `tstep`.

A linear circuit needs one solve per step, and the factorization is reused whenever
the matrix is unchanged (a constant step, or every point of a linear DC sweep).

## Results

An analysis returns a `Dataset`: an optional axis (sweep values, time, later
frequency) and named `Signal`s. Names follow LTspice (`V(node)`, `I(device)`) and so
do the signs: a device current is positive when it flows from the device's first node,
through the device, to its second node. A voltage source that delivers power therefore
reports a negative current.
