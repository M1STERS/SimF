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
                    (planned)       (planned)     (planned)

  simf-io (.raw, CSV)
```

- **simf-core**: the engine. It must not depend on file formats or user interfaces.
  Its `elements` are the ideal primitives (R, C, L, K, sources).
- **simf-devices**: semiconductor models from their published equations: the diode,
  the Gummel-Poon bipolar transistor, the level-1 MOSFET, and the voltage- and
  current-controlled switches.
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
the solve until the solution stops changing (see [Newton-Raphson](#newton-raphson)).
Linear circuits need a single solve.

## Devices and matrix slots

Every element implements the `Device` trait:

1. `branch_count()` and `internal_node_count()` say how many extra unknowns it needs:
   branch currents, and internal nodes such as the one between a diode's junction and
   its series resistance. Internal nodes are numbered after the circuit's nodes and
   are not reported in the results.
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

Nonlinear devices also implement:

- `linearize()`, called once per Newton iteration before `load()`. The device reads
  its controlling voltages from the iterate, limits their change, and stores the
  operating point `load()` stamps. It takes `&mut self`, so `load()` stays read-only.
  The limiting needs the voltage the device was *linearized* at last time (SPICE's
  `state0`), which is not the previous iterate whenever limiting happened, so the
  device keeps it.
- `converged()`, SPICE's device convergence test: on the new iterate, the current its
  linearization predicts must be within tolerance of the current it was linearized
  at.

A transistor is written as currents between its (internal) nodes, each a function of
a few controlling voltages: for a BJT, base-emitter, base-collector and
collector-emitter currents that depend on `vbe` and `vbc`. The `Branch` helper in
`simf-devices` reserves the slots of one such current and stamps its linearization
`i(v*) + Σ g_k·(v_k - v_k*)`, so a device only computes currents and their partial
derivatives. The equations are written for NPN and NMOS devices; PNP and PMOS negate
the voltages and currents, which leaves the derivatives unchanged.

Because the set of slots is fixed after setup, the matrix sparsity pattern never
changes. A sparse solver can therefore analyze the pattern once and only refactor the
numbers on each iteration.

## Linear solvers

Analyses only see the `LinearSolver` trait (`analyze`, `factor`, `solve`). Today it is
implemented by `DenseLu` (faer's partial-pivoting LU), which is simple and robust for
small circuits. A sparse LU will plug in behind the same trait for large circuits.

A pivot that is tiny compared to the largest entry of its column is reported as a
singular matrix and names the unknown where it happened. The comparison is per column
because MNA columns have very different scales: a capacitor at a tiny time step puts
1e10 in its node columns while a voltage source's branch column holds ±1.

## Newton-Raphson

`LoadContext::iteration` tells nonlinear devices how to take their voltages:

- `Junction`: the first iteration of a solve from scratch. Each junction starts at its
  critical voltage instead of the all-zero guess (0 V if the device is `off`), as in
  SPICE's `MODEINITJCT`. This iteration never counts as converged.
- `FromSolution`: the first iteration from a solution (the previous time point, sweep
  point or stepping stage). Voltages are taken as they are.
- `Next`: every later iteration. The change of each junction voltage is limited with
  SPICE3's `pnjlim`: above the critical voltage, a jump of more than `2·N·Vt` becomes a
  logarithmic step that follows the exponential. An iteration in which anything was
  limited is not converged.

Each device limits its own voltages, as SPICE3 does: the BJT uses `pnjlim` on `vbe`
and `vbc`; the MOSFET uses `fetlim` on the gate voltage, `limvds` on the drain voltage
and `pnjlim` on the bulk junction of the source side.

A switch has a state instead of a voltage to limit. It follows the iterates (on above
`VT+VH`, off below `VT-VH`, unchanged in between), and an iteration in which a switch
changed state is not converged. A solve from scratch first settles the state without
hysteresis, from the `on`/`off` keyword, as SPICE3's `MODEINITFIX` phase does. Every
time step starts from the state of the last accepted time point, so a rejected step
leaves no trace.

An iteration has converged when every unknown changed by less than
`reltol·|x| + vntol` (voltages) or `+ abstol` (currents), nothing was limited, and every
device's `converged()` agrees. Transistors test their conduction currents only (collector
and base, drain and bulk): charging currents are differences of terms that grow as
1/step, so at tiny steps their rounding alone would exceed `abstol`. A reported device
current is the model's current at the final solution.

A DC solution from scratch (`.op`, the first point of `.dc`, the start of a `.tran`)
tries, in order, as SPICE does:

1. **Newton** from the junction start, up to `itl1` iterations. Nodes with a `.nodeset`
   are held at their voltages (their equation replaced) for a first solution, then
   released for a second one.
2. **gmin stepping**: a conductance from every node to ground, starting at 1e-2 S, makes
   the circuit nearly linear. Each converged stage starts the next with a smaller
   conductance (by up to 10×; less after a failure), until it is removed.
3. **Source stepping**: every source starts at 0 and is raised to its full value in
   steps that grow after quick successes and shrink after failures.

`Simulator::last_dc_strategy()` says which one worked. The other points of a DC sweep
start from the previous point, and a transient step from the previous time point (with
`itl4` iterations; on failure the step is cut by 8).

## Nonlinear charges

A nonlinear device keeps one `StateHistory` per charge, as capacitors do. In a
transient step, the integration formula writes the charging current at the new point
as `a0·q + rest`. Around the operating point `v*`, this becomes a conductance
`a0·dq/dv(v*)` plus a current source, added to the device's DC linearization:

```text
i(v) ≈ [cd(v*) + a0·q(v*) + rest] + [gd(v*) + a0·C(v*)]·(v - v*)
```

`accept()` commits `q` at the accepted solution, and `truncation_step()` estimates the
truncation error of `q` like any capacitor's charge. Every charge of a device counts
there. (SPICE3 leaves out the BJT's external base-collector charge.)

Two charges need more than that:

- A charge that depends on two voltages stamps both derivatives. The BJT's
  base-emitter diffusion charge `TF·Ibe/qb` depends on `vbc` through the base charge
  `qb`, so it adds `a0·∂q/∂vbc` between the base-emitter current and `vbc`.
- Meyer's gate capacitances of the MOSFET are not derivatives of a charge. As in
  SPICE3, the gate charge is integrated step by step,
  `q(n+1) = q(n) + ½·(C(n) + C(n+1))·(v(n+1) - v(n))`, so the device also keeps the
  gate voltages and capacitances of the last accepted point.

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
