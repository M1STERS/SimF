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
  sources, and inductors later) adds a branch-current unknown and the equation that
  defines its voltage.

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

Before any matrix is built, devices report their DC connections (`DcEdge`):

- `Conductive`: a finite-impedance path (resistor).
- `VoltageDefined`: a fixed voltage (voltage source, E, H).

Two union-find passes then catch the most common netlist mistakes with a clear message:

- **Floating nodes:** nodes with no DC path to ground (including nodes driven only by
  current sources).
- **Voltage-source loops:** a voltage-defining element that connects two nodes already
  tied together by other voltage-defining elements.

## Results

An analysis returns a `Dataset`: an optional axis (sweep values, later time or
frequency) and named `Signal`s. Names follow LTspice (`V(node)`, `I(device)`) and so
do the signs: a device current is positive when it flows from the device's first node,
through the device, to its second node. A voltage source that delivers power therefore
reports a negative current.
