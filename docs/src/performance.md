# Performance

Phase 4 makes SimF fast on large circuits and on many runs of one circuit. Every step
of that work is measured, so this page starts with the measurements: the benchmark
circuits, how to run them, the numbers before any optimization, and what each step
changed.

## Running the benchmarks

```sh
cargo xtask bench            # every benchmark (about ten minutes)
cargo xtask bench --quick    # fewer samples (about 40 seconds)
cargo xtask bench grid_op    # only the benchmarks whose name matches "grid_op"
```

The benchmarks use [criterion](https://crates.io/crates/criterion). Its own report
goes to stderr. `cargo xtask bench` prints a Markdown table of the mean times on
stdout. criterion keeps the last results in `target/criterion` and reports the change
since the previous run, so run the benchmarks before and after a change.

The filter is a regular expression, matched against full names such as
`factor/sparse/2025`: `parse` also matches `factor/sparse`, and `^parse` does not.

A laptop or a small desktop can slow down after a few minutes of full load. On the
machine below, the groups that came last in a run of the whole suite were up to 1.5
times slower than when run alone. To compare two versions, run the group you changed
on its own.

CI runs `cargo xtask bench --quick` on every push and pull request, and puts the table
in the job summary. It never fails the build, because timings on shared runners vary
from run to run.

## Where the time goes: `--stats`

`simf run --stats` prints what the simulation did after the results, on stderr. Here
is a chain of 50 CMOS inverters:

```text
Statistics
  unknowns           254 (1356 matrix entries)
  Newton iterations  768
  factorizations     768 (0 more skipped: matrix unchanged)
  solves             766
  time points        184 accepted, 29 rejected
  evaluating devices 7.046 ms
  writing the matrix 2.379 ms
  factoring          14.662 ms
  solving            1.826 ms
  reading netlist    0.757 ms
  simulating         34.022 ms in total
```

"Evaluating devices" is the nonlinear devices' models, evaluated around each iterate
(`linearize`). "Writing the matrix" is every device writing its part of the equations
(`load`, or `load_ac` in an AC analysis). Until Phase 4e the two were one line,
"building equations". The rest of "simulating" is everything else `simulate` does. Part of it runs once: building the circuit from the netlist,
checking its topology, and the solver's analysis of the matrix structure. The rest is
the analysis's own bookkeeping, such as step control and recording the results. Here
two factorizations
found the matrix numerically singular, so their Newton attempts ended without a solve
(see [Newton-Raphson](architecture.md#newton-raphson)). Times vary by a few percent
from run to run.

## The benchmark circuits

The test circuits (`tests/circuits`) have 60 unknowns at most, too few to show how the engine
scales. The crate `simf-bench` generates circuits of any size, each tested at a small
size against a property it must have (see `crates/simf-bench/tests`):

| Benchmark | Circuit | Analysis | Unknowns | What it stresses |
| --- | --- | --- | --- | --- |
| `grid_op` | n×n mesh of resistors | `.op` | n² | One large, sparse linear solve |
| `rc_ladder_tran` | n RC sections | `.tran` | n + 2 | Many time steps of a linear circuit |
| `diode_ladder_dc` | n resistor and diode sections, swept in 101 points | `.dc` | 2n + 2 | Newton iterations on many junctions |
| `behavioral_chain_dc` | The same ladder with behavioral current sources, `I=1m*tanh(v/0.5) + 0.2m*v**3`, in place of the diodes | `.dc` | n + 2 | Formulas and their derivatives at every iteration |
| `inverter_chain_tran` | n CMOS inverters in a row | `.tran` | 5n + 4 | MOSFETs switching one after another |
| `ring_oscillator_tran` | A ring of n CMOS inverters, 5 periods | `.tran` | 5n + 2 | MOSFETs switching all the time |
| `opamp_chain_ac` | n op-amp buffers (`opamp_boyle.lib`) | `.ac` | 24n + 4 | Subcircuits, `POLY` sources, complex solves |
| `digital_chain_tran` | A clock through n digital inverters (`A` devices), 10 periods | `.tran` | 2 | The digital engine: events, with almost no analog circuit (see [The digital chain](#the-digital-chain-phase-6c)) |
| `parse/grid` | The n×n mesh's netlist | parsing | | The netlist reader |
| `factor/dense`, `factor/sparse`, `solve/dense`, `solve/sparse` | The nodal matrix of an n×n grid (size = unknowns) | | | The two linear solvers alone |
| `step_scaling/threads` | 64 runs of a 20-stage inverter chain (`.step param run 1 64 1`), size = threads | `.tran` | 104 | The runs of a `.step` on 1 to 16 threads |

To run one of these circuits through the `simf` command:

```sh
cargo run -p simf-bench --example generate -- inverter-chain 50 > chain.cir
cargo run --release -p simf-cli -- run chain.cir -q --stats
```

## Baseline: the dense solver (Phase 4a)

Measured on an AMD Ryzen 7 250 (8 cores, 16 threads) under Windows 11, with Rust 1.99
and a release build. Everything runs on one thread.

| Benchmark | Size | Mean time |
| --- | ---: | ---: |
| grid_op | 10 | 228 µs |
| grid_op | 20 | 2.38 ms |
| grid_op | 40 | 69.2 ms |
| rc_ladder_tran | 10 | 193 µs |
| rc_ladder_tran | 100 | 4.06 ms |
| rc_ladder_tran | 400 | 143 ms |
| diode_ladder_dc | 10 | 814 µs |
| diode_ladder_dc | 100 | 46.1 ms |
| diode_ladder_dc | 200 | 381 ms |
| inverter_chain_tran | 10 | 4.56 ms |
| inverter_chain_tran | 50 | 260 ms |
| ring_oscillator_tran | 11 | 79.0 ms |
| ring_oscillator_tran | 31 | 1.05 s |
| opamp_chain_ac | 1 | 584 µs |
| opamp_chain_ac | 5 | 11.3 ms |
| opamp_chain_ac | 20 | 483 ms |
| parse/grid | 10 | 152 µs |
| parse/grid | 100 | 21.3 ms |
| factor/dense | 100 | 31.0 µs |
| factor/dense | 400 | 1.35 ms |
| factor/dense | 900 | 11.3 ms |
| factor/dense | 2025 | 110 ms |
| solve/dense | 100 | 3.23 µs |
| solve/dense | 400 | 27.6 µs |
| solve/dense | 900 | 126 µs |
| solve/dense | 2025 | 1.98 ms |

Where the time of the largest circuits goes, from `--stats`:

| Circuit | Unknowns | Building equations | Factoring | Solving | Total |
| --- | ---: | ---: | ---: | ---: | ---: |
| grid 40 | 1,600 | 0.02 ms | 60.8 ms (84 %) | 1.7 ms | 72.6 ms |
| RC ladder 400 | 402 | 0.6 ms | 115 ms (88 %) | 6.9 ms | 131 ms |
| diode ladder 200 | 402 | 3.1 ms | 397 ms (96 %) | 9.8 ms | 415 ms |
| inverter chain 50 | 254 | 15.1 ms | 412 ms (91 %) | 11.3 ms | 454 ms |
| inverter chain 200 | 1,004 | 387 ms | 40.9 s (95 %) | 1.4 s | 43.0 s |
| ring oscillator 31 | 157 | 89 ms | 1.08 s (83 %) | 63 ms | 1.29 s |
| op-amp chain 20 | 484 | 0.7 ms | 529 ms (96 %) | 11.0 ms | 552 ms |

What this shows:

- **Factoring dominates.** From about 150 unknowns on, the dense LU factorization is
  83 % to 96 % of the run time. Its cost grows with the cube of the size: from 100 to
  2,025 unknowns it grows 3,500 times. A 200-stage inverter chain (about 1,000
  unknowns) takes 43 s, of which 41 s is factoring. The sparse solver of Phase 4b
  addresses this.
- **Building the equations is small.** The devices' work is at most 7 % of the run
  time, in the ring oscillator. Whether it matters once factoring is fast is what
  [4e](#parallel-device-evaluation-phase-4e) measured.
- **Parsing is linear.** The 100×100 grid's netlist (19,801 elements) is read in
  21 ms.

## The sparse solver (Phase 4b)

Phase 4b added `SparseLu` (see [Linear solvers](architecture.md#linear-solvers)) and
made it the default. Same machine and build as the baseline. Each benchmark time is
the faster of two runs: one of the whole suite, and one of its group alone (see
[Running the benchmarks](#running-the-benchmarks)).

### Dense against sparse

The solver benchmarks factor and solve the nodal matrix of an n×n grid:

| Unknowns | Factor, dense | Factor, sparse | Ratio | Solve, dense | Solve, sparse | Ratio |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 331 ns | 225 ns | 1.5 | 94.8 ns | 89.3 ns | 1.1 |
| 9 | 574 ns | 563 ns | 1.0 | 264 ns | 153 ns | 1.7 |
| 16 | 1.22 µs | 1.26 µs | 1.0 | 395 ns | 217 ns | 1.8 |
| 36 | 4.11 µs | 3.86 µs | 1.1 | 968 ns | 411 ns | 2.4 |
| 64 | 11.8 µs | 8.90 µs | 1.3 | 1.96 µs | 686 ns | 2.9 |
| 100 | 40.3 µs | 17.5 µs | 2.3 | 3.35 µs | 1.17 µs | 2.9 |
| 400 | 1.30 ms | 155 µs | 8.4 | 27.6 µs | 6.17 µs | 4.5 |
| 900 | 10.6 ms | 734 µs | 14 | 113 µs | 17.3 µs | 6.5 |
| 2,025 | 107 ms | 2.72 ms | 39 | 1.86 ms | 49.2 µs | 38 |
| 10,000 | | 34.6 ms | | | 370 µs | |
| 40,000 | | 331 ms | | | 2.86 ms | |

The dense solver is not run above 2,025 unknowns: at 10,000 its matrix alone would
take 800 MB.

- **The two never cross.** From 9 to 36 unknowns they factor equally fast, within
  the run-to-run variation. From 64 on the sparse solver pulls away, and it is 39
  times faster at 2,025 unknowns. It solves faster at every size.
- **A mesh is the hard case for the sparse solver.** Eliminating a node of a
  two-dimensional mesh couples its neighbours, so the factors fill in. From 2,025 to
  40,000 unknowns, 20 times the size, factoring takes 122 times as long. In the
  chains of the engine benchmarks, the time per factorization grows in proportion to
  the size. In the RC ladder it goes from 16 µs at 402 unknowns to 76 µs at 2,002.

A grid is a poor stand-in for a small circuit. A 3×3 grid's matrix has 33 non-zero
entries out of 81, and an MNA matrix has a voltage source's branch rows, with zeros
on the diagonal. So the test circuits were run with each solver
(`simf run --stats --solver dense|sparse`, median of three runs), and their factoring
time was divided by their number of factorizations:

| Unknowns | Circuits | Factorizations | Dense, per factorization | Sparse, per factorization | Ratio |
| --- | ---: | ---: | ---: | ---: | ---: |
| 2–9 | 42 | 55,529 | 0.65 µs | 0.39 µs | 1.7 |
| 10–14 | 7 | 6,783 | 1.03 µs | 0.60 µs | 1.7 |
| 20–31 | 5 | 10,297 | 3.13 µs | 1.65 µs | 1.9 |
| 53–58 | 4 | 2,209 | 21.9 µs | 3.39 µs | 6.5 |

On real circuits the sparse solver is faster at every size, down to 2 unknowns. So
`Auto`, the default, uses it at every size. The dense solver stays, behind
`--solver dense`, as the reference the sparse one is checked against.

### The engine benchmarks

| Benchmark | Size | Unknowns | Dense (4a) | Sparse (4b) | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| grid_op | 10 | 100 | 228 µs | 226 µs | 1.0 |
| grid_op | 40 | 1,600 | 69.2 ms | 5.26 ms | 13 |
| grid_op | 100 | 10,000 | | 59.0 ms | |
| rc_ladder_tran | 10 | 12 | 193 µs | 134 µs | 1.4 |
| rc_ladder_tran | 400 | 402 | 143 ms | 5.36 ms | 27 |
| rc_ladder_tran | 2000 | 2,002 | | 33.2 ms | |
| diode_ladder_dc | 10 | 22 | 814 µs | 439 µs | 1.9 |
| diode_ladder_dc | 200 | 402 | 381 ms | 7.17 ms | 53 |
| diode_ladder_dc | 1000 | 2,002 | | 38.7 ms | |
| inverter_chain_tran | 10 | 54 | 4.56 ms | 2.62 ms | 1.7 |
| inverter_chain_tran | 50 | 254 | 260 ms | 31.6 ms | 8.2 |
| inverter_chain_tran | 200 | 1,004 | | 391 ms | |
| ring_oscillator_tran | 11 | 57 | 79.0 ms | 46.6 ms | 1.7 |
| ring_oscillator_tran | 31 | 157 | 1.05 s | 277 ms | 3.8 |
| opamp_chain_ac | 1 | 28 | 584 µs | 324 µs | 1.8 |
| opamp_chain_ac | 20 | 484 | 483 ms | 6.78 ms | 71 |
| opamp_chain_ac | 100 | 2,404 | | 52.3 ms | |

How much each circuit gains follows how much of its time went into factoring:

- The grid, the two ladders and the op-amp chain, at 400 to 1,600 unknowns, are 13
  to 71 times faster.
- The MOSFET circuits are 8.2 and 3.8 times faster. The devices' work is now a large
  part of their time (below).
- Small circuits are 1.4 to 1.9 times faster. The exception is the 10×10 grid, which
  factors once.

Parsing did not change (167 µs and 21.5 ms for the two grids).

### Where the time goes now

From `--stats`, the median of three runs, with the dense totals of the
[baseline](#baseline-the-dense-solver-phase-4a):

| Circuit | Unknowns | Building equations | Factoring | Solving | Total | Dense total (4a) | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| grid 40 | 1,600 | 0.01 ms | 2.2 ms (35 %) | 0.05 ms | 6.2 ms | 72.6 ms | 12 |
| grid 200 | 40,000 | 2.3 ms | 320 ms (63 %) | 3.4 ms | 506 ms | | |
| RC ladder 400 | 402 | 0.38 ms (6 %) | 1.2 ms (17 %) | 0.61 ms | 6.9 ms | 131 ms | 19 |
| RC ladder 2000 | 2,002 | 2.6 ms (7 %) | 6.5 ms (18 %) | 3.2 ms | 36.7 ms | | |
| diode ladder 200 | 402 | 1.1 ms (13 %) | 4.0 ms (48 %) | 0.75 ms | 8.3 ms | 415 ms | 50 |
| diode ladder 1000 | 2,002 | 7.1 ms (16 %) | 21.3 ms (47 %) | 4.0 ms | 44.9 ms | | |
| inverter chain 50 | 254 | 9.7 ms (28 %) | 14.8 ms (43 %) | 1.8 ms | 34.5 ms | 454 ms | 13 |
| inverter chain 200 | 1,004 | 136 ms (31 %) | 191 ms (44 %) | 22 ms | 436 ms | 43.0 s | 99 |
| inverter chain 1000 | 5,004 | 3.99 s (35 %) | 4.70 s (41 %) | 0.55 s | 11.4 s | | |
| ring oscillator 31 | 157 | 79 ms (29 %) | 129 ms (47 %) | 14 ms | 273 ms | 1.29 s | 4.7 |
| ring oscillator 101 | 507 | 956 ms (29 %) | 1.59 s (49 %) | 158 ms | 3.28 s | | |
| op-amp chain 20 | 484 | 0.12 ms (1 %) | 4.0 ms (46 %) | 0.52 ms | 8.6 ms | 552 ms | 64 |
| op-amp chain 100 | 2,404 | 0.70 ms (1 %) | 33.8 ms (59 %) | 2.9 ms | 57.1 ms | | |

What this shows:

- **Factoring is no longer most of the time.** It was 83 % to 96 % with the dense
  solver.
  - Now it is 41 % to 49 % in the nonlinear transients and sweeps, and 17 % to 18 %
    in the RC ladder.
  - It is 35 % to 63 % where a few factorizations do all the work: the grid's one,
    and the op-amp chain's 83.
- **Building the equations is now about 30 % in the MOSFET circuits.** It is 28 % to
  35 % in the inverter chains and 29 % in the ring oscillators. That meets the
  threshold set for 4e (about 30 %), so evaluating devices in parallel is worth
  trying. [4e](#parallel-device-evaluation-phase-4e) tried it.
  - It also bounds what 4e can gain. If that share took no time at all, the
    1,000-stage chain would be 1.5 times faster.
  - In the diode ladders building the equations is 13 % to 16 %; in the linear
    circuits and the op-amp chain, under 10 %.
- **Long chains cost more than their size.** The 1,000-stage inverter chain has five
  times the unknowns of the 200-stage one, but takes 26 times as long.
  - Its end time grows with its length, because the step has to travel through
    every stage, so the time steps grow with the length: there are 11,047
    factorizations against 2,391.
  - Every time step solves the whole chain, so the cost grows with the square of
    the length.
- **The rest of "simulating" now shows.**
  - In the 200×200 grid, 180 ms of the 506 ms is work done once: building a circuit
    of 79,600 resistors, checking its topology, and analyzing its matrix structure.
    `--stats` does not break that down yet.
  - In the RC ladder, two thirds of the time is outside the three measured parts.
    It is mostly the transient analysis's own work, such as step control and
    recording 2,002 signals at every time point.

## `.step` in parallel (Phase 4c)

The runs of a `.step` share nothing, so they run in parallel (see
[Parameter steps](architecture.md#parameter-steps-step)). The `step_scaling`
benchmark simulates 64 runs of a 20-stage inverter chain, each about 8.6 ms of work,
with 1 to 16 threads (`--jobs`). Same machine as above: 8 cores, 16 threads.

| Threads | Mean time | Speedup | Efficiency |
| ---: | ---: | ---: | ---: |
| 1 | 551 ms | 1.00 | 100 % |
| 2 | 284 ms | 1.94 | 97 % |
| 4 | 151 ms | 3.64 | 91 % |
| 8 | 97.4 ms | 5.65 | 71 % |
| 16 | 75.9 ms | 7.26 | 45 % |

Efficiency is the speedup divided by the number of threads.

- **The target was met, by a small margin.** Phase 4 aimed at a speedup of at least
  0.7 times the number of threads, up to the number of cores. At 8 threads it is
  5.65, or 0.71 per thread.
- **Up to 4 threads the runs scale almost perfectly** (91 % or more). Where the rest
  goes from there has not been measured. Two likely causes are the processor's lower
  clock speed when every core is busy, and the memory the cores share.
- **16 threads add 28 % over 8.** Two threads share each core.

`cargo xtask bench` prints this table after the others, and so does the CI job.

## Parallel device evaluation (Phase 4e)

The idea was to split each Newton iteration in two:

1. The nonlinear devices evaluate their models (`linearize`) on several threads.
2. One thread then writes the matrix, in device order.

Each device reads only the iterate and writes only its own state, so the results
would be identical bit for bit with any number of threads. It was to be kept only if
it made the 1,000-stage inverter chain at least 1.2 times faster on 8 threads, with
small circuits at most 2 % slower. It was built, measured, and not kept.

### How much time evaluating devices takes

`--stats` now shows evaluating the devices and writing the matrix apart. Each figure
is from one run on one thread, after the sparse solver of 4b:

| Circuit | Evaluating devices | Writing the matrix | Factoring | Total |
| --- | ---: | ---: | ---: | ---: |
| diode ladder 200 | 0.73 ms (9 %) | 0.40 ms | 4.26 ms | 8.45 ms |
| diode ladder 1000 | 4.49 ms (10 %) | 2.70 ms | 21.7 ms | 44.9 ms |
| inverter chain 50 | 7.33 ms (21 %) | 2.50 ms | 15.1 ms | 35.4 ms |
| inverter chain 200 | 123 ms (23 %) | 62 ms | 216 ms | 536 ms |
| inverter chain 1000 | 3.31 s (22 %) | 2.27 s | 5.61 s | 14.8 s |
| ring oscillator 31 | 67 ms (22 %) | 22 ms | 137 ms | 303 ms |
| ring oscillator 101 | 860 ms (23 %) | 291 ms | 1.78 s | 3.82 s |

Evaluating devices is about 22 % of the run time in the MOSFET circuits. That was
above the 15 % under which 4e would have stopped without parallel code. It also
bounds the gain: even if evaluating took no time at all, the 1,000-stage chain would
be 1.3 times faster, and 8 perfect threads would make it 1.24 times faster.

### What was measured

The devices were evaluated on rayon's thread pool, capped by `--jobs` like the runs of
a `.step`. Results were identical bit for bit to one thread with 2, 3, 4 and 16
threads. The 1,000-stage chain ran four times with `--jobs 1` and four times with
`--jobs 8`. Each pair ran back to back, alternating which came first, with a pause
between pairs:

| Pair | 1 thread | 8 threads | Speedup |
| ---: | ---: | ---: | ---: |
| 1 | 10.52 s | 9.47 s | 1.11 |
| 2 | 10.18 s | 9.30 s | 1.10 |
| 3 | 13.23 s | 12.78 s | 1.03 |
| 4 | 10.95 s | 10.25 s | 1.07 |

Factoring is the same single-threaded work in every run, and it agreed within each
pair to 4 %. Between pairs it varied by 30 %, which is why only pairs are compared.

Smaller circuits lose. In the next benchmark each simulation also starts its thread
pool, as one `simf run` does:

| MOSFETs (inverter chain) | 1 thread | 8 threads |
| ---: | ---: | ---: |
| 16 | 3.90 ms | 9.47 ms |
| 64 | 26.2 ms | 49.8 ms |
| 256 | 310 ms | 344 ms |
| 512 | 1.20 s | 1.16 s |

### Why it gains so little

- **The threads are woken in every iteration.** They fall asleep while one thread
  factors the matrix, and waking them costs about 30 µs per iteration on this
  machine. Evaluating the 1,000-stage chain's 2,000 MOSFETs therefore became only 2.9
  times faster on 8 threads (2.39 s to 0.82 s), not 8 times.
- **The single-threaded parts get slower.** After the threads evaluate the devices,
  the devices' new state sits in the other cores' caches, and writing the matrix
  must fetch it from there. In the 200-stage chain, writing the matrix went from
  42 ms to 56 ms.

Three variants changed nothing:

- one contiguous block of devices per thread;
- the same block for the same thread in every iteration, so that it stays in one
  core's cache;
- moving the arithmetic of the MOSFET, BJT and diode companion models from `load`
  into `linearize`, so that more of the work runs in parallel.

### Decision

1.03 to 1.11 times is below the 1.2 the change had to reach, so it is not part of
SimF. `--stats` keeps the split timings. The [roadmap](roadmap.md) lists what it would
take, under its planned additions.

## Behavioral sources (Phase 5b)

A behavioral source evaluates its compiled formula and every derivative on each Newton
iteration (see [Architecture](architecture.md#expressions)). `--stats` on the
200-section `behavioral_chain` and `diode_ladder`, release build:

| Circuit | Newton iterations | Evaluating devices | Per device and iteration | Total |
| --- | --- | --- | --- | --- |
| behavioral chain 200 | 202 | 5.03 ms | 124 ns | 13.4 ms |
| diode ladder 200 | 265 | 0.80 ms | 15 ns | 8.6 ms |

A formula of about ten operations with a `tanh` and a power costs about 8 times a
compiled diode model. The chain still needs fewer iterations and less factoring, since
it has no internal nodes. Formulas are interpreted, one operation at a time; compiling
them to machine code would be the next step if behavioral sources ever dominate a
simulation.

## Refined solves (Phase 5c)

A refined solve computes the residual `b − A·x` beyond double precision and corrects
the solution with the same factors (see
[Architecture](architecture.md#refined-solves)). Refining every Newton solve, with
the correction only where the backward error is above 4 `ε`, was measured first. On
this machine the criterion benchmarks of one build drifted by up to 2× between two
runs, so the cost was measured with interleaved runs instead: without and with
refinement in turn, nine of each, comparing the fastest `simulating` time of each
(release build):

| Circuit | Newton iterations | Corrections | Without | Refining every solve |
| --- | ---: | ---: | ---: | ---: |
| grid 100 (`.op`) | 1 | 1 | 69.6 ms | +2.6 % |
| rc ladder 2000 | 187 | 95 | 37.1 ms | +14.5 % |
| diode ladder 1000 | 270 | 0 | 41.9 ms | +14.0 % |
| inverter chain 200 | 2,378 | 556 | 416 ms | +10.6 % |
| ring oscillator 31 | 10,118 | 3,038 | 287 ms | +8.3 % |
| op-amp chain 100 (`.ac`) | 12 | 12 | 61.7 ms | +3.8 % |
| `ua741_tran` | 8,348 | 8,347 | 28.6 ms | +17.0 % |
| `opamp_macromodel_tran` | 4,308 | 4,308 | 13.3 ms | +29.0 % |
| `tran_rl_step` | 2,023 | 1,898 | 0.78 ms | +45.9 % |
| `bjt_switch` | 21,485 | 1,955 | 25.4 ms | +7.2 % |
| `lm358_tran` | 17,029 | 34,051 | 305 ms | +19.7 % |

The diode ladder never needed a correction and still paid 14 %: the residual is a pass
over every matrix entry, which in a sparse circuit costs about as much as factoring.
Checking only the solution Newton was about to accept, plus every iteration from the
third on, saved little (ring oscillator +5.4 %, diode ladder +3.4 %) and made the
LMx58B transient slower (+36 %), since a corrected solution sent Newton back for more
iterations.

So SimF checks once per analysis, at its first DC solution, and refines every solve
only in circuits that are badly scaled there (backward error above 1e-6), plus any
time point where Newton fails. Of the 73 test circuits then only the four with the LMx58B
are badly scaled, and the others run exactly as before, for the price of one
residual per analysis. Of the benchmark circuits, the op-amp chain is badly scaled at
its operating point (one more Newton iteration, one correction), and two time points
of the 11-stage ring oscillator were solved again with refined solves; the grid, the
ladders, the inverter chains and the larger ring oscillators are not refined at all.

## Digital edges on analog nodes (Phase 6b)

An input that watches an analog node is read where the node crosses its threshold,
located like a rule's trigger by retaking the step (see
[Architecture](architecture.md#analogdigital-bridges)). When an output steps the node
it drives, a node on a resistor jumps at once. That made the search slow: after the
step, the next one was a tenth of the gap to the next breakpoint, the jump lay at its
start, and each retake ended the step at the interpolated crossing, which shrank it by
a constant factor only, until the limit of 10 retakes. The input was then read up to
30 fs late (at `tstop` = 1 µs, where the target is 1 fs). So after an output jumps, the
next step is now half the crossing tolerance, and the steps then go on as before.

Measured with `--stats` on chains of 20 buffers driven by a 10 MHz clock for 1 µs, so
400 edges, each net loaded by 1 kΩ (R) or by 1 pF (C, 1 ps with the default 1 Ω
`Rout`):

| Chain | Newton iterations before | after | Steps retaken before | after |
| --- | ---: | ---: | ---: | ---: |
| R, `Td` = 1 ns, step | 9,887 | 2,688 | 3,820 | 20 |
| R, `Td` = 0, step | 2,507 | 808 | 240 | 20 |
| C, `Td` = 1 ns, step | 11,767 | 13,207 | 5,060 | 2,740 |
| C, `Td` = 0, step | 5,018 | 4,943 | 1,510 | 1,365 |
| R, `Td` = 1 ns, ramps of 1 ns | 4,667 | 4,667 | 400 | 400 |
| C, `Td` = 1 ns, ramps of 1 ns | 11,427 | 11,427 | 1,620 | 1,620 |
| No loads: digital nets, `Td` = 1 ns, step | 2,288 | 2,688 | 20 | 20 |

With resistors, the edges are read within 0.25 fs per stage instead of 28 fs, for a
quarter of the work. With 1 pF, the curve after the step is an RC of 1 ps: before, the
step after the change was accepted across it (its truncation error looked only at the
points before the change) and the crossing ended up 0.3 ps late per stage, 9.3 ps after
20 stages; now the point just after the change lets the truncation error see the
curve, which is followed in steps of about 15 fs, and the 20 stages are within 0.04 ps,
for 12 % more Newton iterations. A ramp, or a `Tau` approach, starts without a jump,
and takes no extra step. A digital net that jumps takes the short step too (Phase 6c),
so that its edge is drawn vertical as well: one more point per edge, 400 here.

## The digital chain (Phase 6c)

`digital_chain_tran` (`simf-bench`'s `digital_chain`) is a 50 MHz clock through n
digital inverters with `Td` = 1 ns, for 10 clock periods plus the chain's delay: every
net after the clock is digital, so the analog circuit is one source, 2 unknowns, and
the time goes to the digital engine and to the results. Measured with
`cargo xtask bench digital_chain` (criterion, 10 samples) and `--stats`:

| n | Time | Time points | Per point |
| ---: | ---: | ---: | ---: |
| 10 | 756 µs | 1,515 | 0.50 µs |
| 100 | 5.59 ms | 2,453 | 2.3 µs |
| 1,000 | 281 ms | 9,832 | 29 µs |

The time grows about as n² at 1,000 stages, for two reasons:

- **Points.** Every change of a digital net is a breakpoint, so the steps end there,
  and the short step after it shows it as a vertical edge; between changes the steps
  start again from a tenth of the gap. With changes 1 ns apart along the chain, that
  is about 8 points per nanosecond, and the run, 205 + n ns, lengthens with n.
- **Results.** Every digital net is recorded at every time point, from its waveform:
  9.8 million values at 1,000 stages, about 26 ns each.

Recording a digital net only where it changes, and leaving out the analog steps
between changes when nothing analog moves, would remove both; neither is done yet.

## The microcontroller (Phase 7h)

These are the times before [Phase 13](#microcontrollers-at-real-time-phase-13), which made
the chip several times faster.

Three of the sketches of `tests/sketches`, run longer: blink for 10 s,
fade for 1 s, and sleep for 10 s with its sketch changed so that it never stops waking
(each one's `circuit.cir` with a longer `.tran`). Each was run with
`simf run <netlist> --quiet --stats` from one release build, on the adaptor, once to
warm arduino-cli's build cache, then in two sets of three interleaved rounds, and
twice more on its own: eight runs each. The last row's variant was run four times.
The times are the "simulating ... in total" lines, fastest to slowest.

The same binary on the same netlist ran up to 1.9 times faster in some runs than in
others (blink: 17.6 s once, 28.9–34.0 s the other seven times): the laptop changes
speed by itself. So the table gives the range, and only the slow end is typical.

| Run | Simulated | Simulating | Simulated per wall second | Time points |
| --- | ---: | ---: | ---: | ---: |
| blink: `delay(50)`, PB5 toggled | 10 s | 17.6–34.0 s | 0.29–0.57 | 1,089 |
| fade: two PWM outputs into RC filters, one fading | 1 s | 1.95–3.46 s | 0.29–0.51 | 21,108 |
| sleep: Power-down, a watchdog wake every 16 ms, an EEPROM write and a printed count each | 10 s | 14.8–27.3 s | 0.37–0.68 | 93,245 |
| the same, only toggling PB5 at each wake | 10 s | 0.043–0.048 s | about 220 | 3,368 |

Where the time goes:

- **The chip.** Blink's circuit takes about 8 ms (writing, factoring and solving its
  1,089 time points); the rest is the ATmega328P executing 160 million clock cycles,
  110 to 210 ns each. `delay()` keeps the chip busy all the time, reading `micros()` in
  a loop, so a quiet sketch costs as much as a busy one.
- **Sleeping costs almost nothing.** With the oscillator stopped the chip skips to its
  next wake: 10 s of Power-down with a wake every 16 ms takes under 50 ms. What the
  sleep case spends is its time awake: the EEPROM write that it waits for (3.4 ms) and
  the count it prints at 9600 baud and waits for (`Serial.flush()`), up to about 5 ms, about
  half of each 16 ms. Printing costs more than blink's `delay()` loop: each bit on TX
  is a change the circuit steps to.
- **Before simulating,** about 2.7 s go to arduino-cli, which SimF runs on every
  netlist that names a sketch, and which finds its build up to date
  ([Microcontrollers](microcontrollers.md#the-firmware)).

The target was real time for a sketch whose pins are quiet; SimF runs at about a third
of it (a half in the laptop's fast runs).
[Phase 13](#microcontrollers-at-real-time-phase-13) reached it.

## Live runs (Phase 8g)

The Uno's speed here is from before [Phase 13](#microcontrollers-at-real-time-phase-13),
which brought it to real time.

Two schematics run [live](gui-live.md) on the wall clock, with the window drawn about
60 times a second at 1920×1080 and the viewer following up to three voltages:
`cargo run --release -p simf-gui --example live_bench -- <schematic> <seconds>`, on
the adaptor: the RC filter twice, the Uno four times. The frame time is the window's
own work, egui's layout and the tessellation into triangles; the GPU's share, drawing
them, is not counted.

| Schematic | Real time | Run time per real second | Frames: median | 95 % | Worst |
| --- | ---: | ---: | ---: | ---: | ---: |
| `rc_filter.simf` (an RC low-pass, 2 traces) | 15 s | 1.00 (paced; 0.99 at the slowest second) | 1.51–1.55 ms | 2.26–2.33 ms | 3.5–4.2 ms |
| `uno_pot_led.simf` (an Uno reading a pot, PWM to an LED, 3 traces) | 20 s | 0.44–0.46 (0.43–0.46 shown) | 1.30–1.34 ms | 1.89–2.23 ms | 45–54 ms |

- **The RC filter keeps up:** the run is held to real time and the window has little
  to do.
- **The Uno runs at 0.44 to 0.46 of real time,** the chip's emulation being the cost,
  as in [the microcontroller](#the-microcontroller-phase-7h) above: the same schematic run
  for 2 s by `simf run` (from the release build, once arduino-cli's build was cached)
  takes 6.46 s, 3.9 to 4.0 s more than a 1 ms run's 2.5 to 2.6 s (two runs of each),
  about 0.5 of real time; the live run's pieces and the window cost the rest.
- **The worst frame, about 50 ms,** is the one in which the viewer's tables reach
  their budget and are thinned at once (the bench records the table's length each
  frame: 429,904 points, then 242,266, for a budget of 430,185 with the run's 38
  signals). It comes once the run has made that many points, after 6 to 9 s of run
  time here, and again each time the table refills; the other frames stay near
  1.3 ms.
- **Starting** the Uno's live run takes 2.3 to 4.6 s, most of it arduino-cli finding the
  sketch's build up to date.

No target was set beyond the Phase 8 plan's: slower than real time is acceptable.
Faster does not happen beyond one time step, or 50 ms after a slow stretch (see
[Live runs](gui-live.md)).

## The ESP32-C3 live (Phase 10f)

These are the figures of Phase 10; for today's see
[Phase 13](#microcontrollers-at-real-time-phase-13).

The same bench, once, on the adaptor, for 20 s, with a bare `esp32c3` wired as the
DevKit wires it (`usb=0`, EN's 10 kΩ and 1 µF, a push button on GPIO9, 330 Ω and an
LED on GPIO4; the viewer following three voltages), running two programs:

| Program | Run time per real second | Frames: median | 95 % | Worst | Started in |
| --- | ---: | ---: | ---: | ---: | ---: |
| the start page's example (`c3_blink`: embassy, waits on its timer and BOOT's interrupt) | 1.00 (slowest second 0.98) | 2.13 ms | 4.23 ms | 7.82 ms | 1.40 s |
| a blinky waiting with esp-hal's `Delay` (polls SYSTIMER) | 0.08 (0.06 at the slowest) | 1.73 ms | 3.36 ms | 7.22 ms | 0.93 s |

- **The example keeps up:** between its timer's wakes the chip sleeps in WFI, which
  the emulator skips to the next event, so the solver's quiet steps are nearly all the
  work.
- **The `Delay` blinky runs at 0.08 of real time:** the CPU executes its polling loop
  instruction by instruction, about 12 times slower than the chip does.
- "Started in" counts reading the schematic and cargo finding the build up to date.

## The ESP32-C3 in batch runs

These too are from before [Phase 13](#microcontrollers-at-real-time-phase-13).

`simf run <netlist> --quiet --stats` from one release build, on the adaptor, in a
console of its own: five programs on a bare `esp32c3` (`usb=0`, 330 Ω and an LED on
GPIO4), each for 2 s of simulated time, in three interleaved rounds. The times are the
"simulating ... in total" lines, fastest to slowest; the programs were built
beforehand, so no cargo runs in them.

| Program | How it waits | Simulating 2 s | Simulated per wall second | Time points |
| --- | --- | ---: | ---: | ---: |
| `blinky` (SimF's firmware: GPIO4 toggled every 500 ms) | esp-hal's `Delay`, polling SYSTIMER | 23.7–25.3 s | 0.079–0.084 | 2,925 |
| `busy` (SimF's firmware: a counted loop, then `spin_loop` for ever) | never: it computes | 19.4–20.8 s | 0.096–0.103 | 3,351 |
| `hello_world` (esp-hal's example) | polling `Instant` | 26.0–26.6 s | 0.075–0.077 | 3,234 |
| `embassy` (SimF's firmware: three 10 ms timers, then one of 20 s) | WFI, until the timer's interrupt | 34–41 ms | 49–59 | 1,377 |
| `embassy_hello_world` (esp-hal's example) | WFI | 43–79 ms | 25–47 | 2,193 |

- **A program that never waits** runs at about 0.1 of real time: SimF counts one cycle
  for each instruction, and these programs run at 80 MHz, so `busy` executes about 8
  million instructions a wall second. A busy wait costs as much (a little more here): `Delay` and `Instant`
  read SYSTIMER in a loop, instruction by instruction.
- **A program that waits in WFI** costs almost nothing while it waits: the emulator
  skips to the next event, and 2 s take 34 to 79 ms.
- **esp-hal's examples** cost what SimF's own programs of the same kind cost. The
  ones that wait in a busy loop take the longest: `hello_world`'s 11 s about 150 s.

The [live run](#the-esp32-c3-live-phase-10f) of a `Delay` blinky ran at 0.08 of real
time, as here.

## Microcontrollers at real time (Phase 13)

Phase 13 gave both chips a fast path, which runs plain instructions back to back while
nothing but the CPU can act ([how it works](architecture.md#in-a-circuit)), and stopped the solver from
starting its integration again at every instant a chip only looks at the circuit. The fast
path changes no result: tests run each program with it and without it and compare the two
chips. The second change leaves out time points, so a circuit's waveforms differ from
earlier versions' within the solver's tolerances.

**Live**, with the bench of the sections above, on the adaptor, 20 s, three runs each:

| Schematic | Before | Now | Slowest second | Frames: median | 95 % | Worst |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `uno_pot_led.simf` | 0.44–0.46 | 1.00 | 0.97 | 1.49–1.53 ms | 2.60–2.61 ms | 78–81 ms |
| the ESP32-C3 DevKit with the LED, running a blinky that waits with `Delay` | 0.08 | 1.00 | 0.96–0.97 | 1.32–1.38 ms | 2.08–2.28 ms | 3.7–5.2 ms |

The run is held to real time, so 1.00 says that the chip keeps up, not how much faster
it could go. The Uno's worst frame is still the one that thins the viewer's tables.
Since then the thinning first leaves out the points the lines do not need (of the Uno's
430,184, 223,998 stay the first time, at 11.8 s) and merges the oldest only when that is
not enough (here from 21 s on); the worst frame stayed about the same, 85 ms in a run of 40 s.

The solver has also learnt to damp the trapezoidal rule's ringing at rest since these
tables were made (see [Transient analysis](architecture.md#transient-analysis)).
12 s of the Uno's circuit take 1,074,236 Newton iterations with it and 1,277,139 without;
a circuit that never rests takes 5 to 20 % more: the 31-stage ring oscillator 10,588 for
10,118, one of 9 stages 3,852 for 3,206.

**In batch runs** (`simf run <netlist> --quiet --stats`, "simulating ... in total"), the
netlists of the sections above, three interleaved rounds:

| Run | Simulated | Before | Now | Simulated per wall second now |
| --- | ---: | ---: | ---: | ---: |
| Uno, blink | 10 s | 17.6–34.0 s | 1.47–1.50 s | 6.7–6.8 |
| Uno, fade | 1 s | 1.95–3.46 s | 0.31 s | 3.2 |
| Uno, sleep | 10 s | 14.8–27.3 s | 8.0–8.3 s | 1.2 |
| C3, `blinky` (`Delay`) | 2 s | 23.7–25.3 s | 1.49–1.59 s | 1.26–1.34 |
| C3, `busy` | 2 s | 19.4–20.8 s | 1.19–1.57 s | 1.27–1.68 |
| C3, `hello_world` | 2 s | 26.0–26.6 s | 1.52–1.54 s | 1.30–1.32 |
| C3, `embassy` | 2 s | 34–41 ms | 16–19 ms | 106–122 |
| C3, `embassy_hello_world` | 2 s | 43–79 ms | 27–31 ms | 65–73 |
| C3, `blinky` with the CPU set to 160 MHz | 2 s | not measured | 2.93–3.08 s | 0.65–0.68 |

- **A C3 set to 160 MHz** runs twice the instructions in a second and is still slower than
  real time when its program never waits in WFI.
- **Sleep gains least:** each printed bit and each pin change is a point the solver
  steps to, and the chip runs in short pieces between them.
- **Fewer time points.** A program that never waits stops now and then for the solver to
  catch up, and each such stop used to cost several short steps: `blinky` took 2,925
  points for its 2 s and takes 323, with or without the fast path.
- **Lockstep** (one instruction at a time with the solver, which only SimF's tests use)
  took about five time points an instruction and now takes one: for 5 ms of simulated time an ATmega's blink loop
  went from 302,496 points to 61,635 (496 ms, now 97 ms), and a C3's busy loop from
  1,072,052 to 214,415 (1.83 s, now 0.32 s).

## The ESP32-C3's new peripherals (Phase 15)

The RMT, the GDMA, the I2C slave and ADC2 add work to the chip's event loop. Measured live
with the bench of the sections above, on the adaptor, 20 s a run, before and after
interleaved, four rounds just after a restart of the computer with nothing else running:

| The DevKit with its LED, running | Before | Now | Slowest second now | Frames now: median | 95 % | Worst |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| a blinky that waits with `Delay` | 1.00 | 1.00 | 0.96–0.98 | 0.93–1.02 ms | 1.35–1.73 ms | 3.5–31 ms |
| a program that redraws the RGB LED 50 times a second (`led.write`, then `delay_millis(20)`) | – | 1.00 | 0.96–0.98 | 0.91–1.16 ms | 1.35–1.97 ms | 12.6–17.5 ms |

- **The margin is small.** The bench takes 61 to 64 % of one core for the blinky, before and
  after, and 67 to 72 % for the RGB LED. Before the restart two of four runs of the RGB
  LED came to 0.95 and 0.96 of real time, their frames slower too; what slowed the
  computer then was not found. With a game running beside it the blinky, before and
  after alike, came to 0.85 and the RGB LED to 0.75.
- **`embassy_spi`** (esp-hal's example, a DMA transfer of 1024 bytes at 100 kHz and back,
  twice): 6.2 s simulated in 6.8 to 8.9 s, 0.7 to 0.9 of real time. It has no target.

## A chip's page (Phase 16)

The start page's web page example (`c3_web.simf`: an ESP32-C3 DevKit that serves its own
page over Wi-Fi) played in a real window of 1200×800 points, with its page open over the
sheet, which asks the chip for news twice a second. A script pressed the buttons; the
measurement starts 5 s after the page is shown and takes 20 s. Three runs of a release
build, on the adaptor, with a browser and an editor open but idle:

| Real time | Slowest second | Frames |
| ---: | ---: | ---: |
| 1.00 (all three) | 0.989–0.990 | 61 a second |

A program that does not use the radio pays nothing for it: the chip alone, running a
blinky, takes 5.9 % less time than before Phase 16 (95 % range 4.7 to 6.7 %, 15
interleaved runs; the same program against itself, 0.3 %). The gain is not the radio's: the
chip's crate is now compiled as one unit.

## GPU compute, measured and dropped (Phase 11)

Phase 11 was to solve batched simulations on the GPU. Before any of it was built, a
throwaway measurement checked whether the gain would be worth it; it was not, and the
phase was dropped. The measurement code was not kept.

**What was measured.** A Monte Carlo `.ac` of a 4th-order Sallen-Key low-pass (two
`opamp_boyle.lib` op-amps, resistors and capacitors at 5 % with `mc()`), 1000 runs of
`.ac dec 100 10 1Meg`: 501 frequencies, so 501,000 complex systems of 58 unknowns
(217 matrix entries, 266 in the factors, 138 multiply-adds per factorization). The
matrices were SimF's own, dumped from the runs. Laptop on the adaptor: Ryzen 7 250
(8 cores, 16 threads), NVIDIA GeForce RTX 5060 Laptop GPU and AMD Radeon 780M, through
wgpu 30 on Vulkan with `SHADER_F64`. Medians of 5.

`simf run` of the circuit takes 592 ms in all, 57 ms of it outside the AC solves (the
same netlist with one frequency).

| The solves alone | 501,000 systems | 5,010,000 systems |
| --- | ---: | ---: |
| SimF's sparse LU, a run per thread, 16 threads | 425 ms | 3752 ms |
| RTX 5060: one thread per system, one fixed pivot order, compute overlapped with reading back | 209 ms | 1116 ms |
| The same fixed-pivot method on the CPU, 16 threads | 126 ms | 797 ms |
| Radeon 780M (integrated), same kernel | 1471 ms | |

- **Accuracy was not the problem.** The GPU's results matched SimF's to 1.2e-13, and
  no system failed its pivot or residual check.
- **Starting the GPU costs 0.27 to 0.37 s** per process (instance, adapter, device,
  pipeline), about all that the GPU saved at 1000 runs.
- **Reading the results back limits the GPU**: 465 MB per 1000 runs, at about
  4.6 GB/s. With the compute alone, the GPU was 4 times faster than SimF's LU; f64 runs
  at 1/64 of the RTX 5060's f32 speed.
- **The CPU won with the GPU's own method.** Choosing the pivots once (Markowitz with a
  0.1 threshold, on one system) and replaying the same elimination for every
  frequency and run removes the work today's solver repeats per factorization. That
  method on the CPU is 3.4 to 4.7 times faster than SimF's LU here, and faster than the
  GPU at both sizes. Phase 13 built it: see
  [AC sweeps with fixed pivots](#ac-sweeps-with-fixed-pivots-phase-13a).

## AC sweeps with fixed pivots (Phase 13a)

An AC sweep now chooses its pivots at a run's first frequency and replays the same
elimination at the others, for as long as the pivots suit (`FixedPivotLu`, see [Linear solvers](architecture.md#linear-solvers)).
The table compares it with the solver used until then, which `--solver sparse` still
selects. The times are `--stats`' "factoring" plus "solving", added up over the threads,
and "simulating"; laptop on the adaptor, the two solvers in turn, medians of 21 runs (5
for the Monte Carlo).

| Circuit | Unknowns | Factor and solve, before | Now | Ratio | Whole simulation, before | Now |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `opamp_chain` 1 | 28 | 0.363 ms | 0.199 ms | 1.8 | 1.06 ms | 0.86 ms |
| `opamp_chain` 20 | 484 | 6.84 ms | 2.76 ms | 2.5 | 12.8 ms | 8.2 ms |
| `opamp_chain` 100 | 2,404 | 37.9 ms | 11.1 ms | 3.4 | 59 ms | 30 ms |
| `monte_carlo_ac` 1000, 1 thread | 58 | 2.73 s | 0.80 s | 3.4 | 4.06 s | 2.06 s |
| `monte_carlo_ac` 1000, 16 threads | 58 | 6.36 s | 1.76 s | 3.6 | 0.62 s | 0.32 s |

- `monte_carlo_ac` is the circuit of the GPU measurement above, generated by
  `cargo run -p simf-bench --example generate -- monte-carlo-ac 1000`.
- A short sweep gains less: `opamp_chain` has 71 frequencies, and the times include the
  operating point's own factorizations, which used the sparse solver then.
- "Now" includes the check of every solution against its equations. No frequency of
  these circuits needed the sparse solver.

## Fixed pivots in every analysis, and less work around each step (Phase 19)

The Mega and Uno example of the start page played live at 0.39 to 0.40 of real time. Each
edge of a PWM takes some 34 time points, and its circuit has 121 unknowns. Two changes
made each point cheaper; its number of time points stayed the same.

**The solver.** `FixedPivotLu` now also solves the matrices of DC and transient analyses.
Each solution is put back into the equations, and what does not satisfy them goes to the
sparse solver (see [Linear solvers](architecture.md#linear-solvers)).

**The work around each step.** With the solver held the same (`--solver sparse`), every
result file is identical, byte for byte, before and after: those of the 94 circuits of
`tests/circuits`, and 0.5 s of each example.

- A snapshot of a chip copied five histories for each pin, nearly all empty: 440 for an
  ATmega2560. Those that a chip in a circuit does not need are no longer there, and an
  empty one is quick to copy.
- A pin that drives one side only no longer writes the zeros of the other.
- A supply that has not moved no longer has its pins' resistances worked out again.
- An output keeps its last 32 to 64 edges. It used to keep every one, so a long live run
  slowly took more memory.
- The lists of recorded points, the copy of the last matrix and the test for values that
  are not finite are made with less work.

`simf run --quiet --stats`, "simulating ... in total"; laptop on the adaptor, the two
versions in turn, the best of 3 to 7 runs:

| Circuit | Unknowns | Before | Now | Ratio |
| --- | ---: | ---: | ---: | ---: |
| Mega and Uno example, 0.5 s | 121 | 1059 ms | 499 ms | 2.1 |
| ESP32 example, 0.5 s | 41 | 431 ms | 245 ms | 1.8 |
| Nano example, 0.5 s | 32 | 228 ms | 147 ms | 1.6 |
| `ua741_tran` | 30 | 28.7 ms | 15.3 ms | 1.9 |
| `opamp_macromodel_tran` | 28 | 13.4 ms | 8.2 ms | 1.6 |
| `bjt_switch` | 9 | 25.3 ms | 15.7 ms | 1.6 |
| `lm358_tran` | 138 | 314 ms | 313 ms | 1.0 |

Live, with no window open, the three examples play at 1.00 of real time over 10 s; the
Mega's first second reached 0.95. In the window, the Mega's was seen at 0.79, 32 s into a run.

- **An LM358 gains nothing.** Its matrices refuse one order after another, and after about
  ten the solver stops choosing.
- **Most of what is left in the Mega's run** is the solver (139 ms), writing the matrix (47 ms),
  running the two chips' programs (about 150 ms, a quarter of it run again after an input
  arrives in what had been run ahead) and recording the points (37 ms).

## Independent parts, and parts at rest (Phase 21)

A transient solves the parts of a circuit that do not affect each other one by one, and
leaves out those at rest (see [Independent parts](architecture.md#independent-parts)). In a
circuit with a microcontroller nearly every pin is a part, and nearly all are at rest.

`simf run --quiet`, the time of the whole command; laptop on the adaptor, the two versions
in turn, the best of 3 runs:

| Circuit | Unknowns | Parts | Before | Now | Ratio |
| --- | ---: | ---: | ---: | ---: | ---: |
| Mega and Uno example, 0.5 s | 121 | 111 | 642 ms | 441 ms | 1.5 |
| Mega with an LCD on I2C, 0.5 s | 117 | 111 | 2289 ms | 1419 ms | 1.6 |
| ESP32 with an LCD on I2C, 0.08 s | 80 | 58 | 6456 ms | 3006 ms | 2.1 |
| Keypad and display, 0.5 s | 86 | 8 | 601 ms | 578 ms | 1.04 |
| LM35 and display, 0.5 s | 86 | 14 | 1132 ms | 1068 ms | 1.06 |

- **The equations now cost little**: evaluating devices, writing the matrix, factoring and
  solving took 717 ms of the Mega with the LCD, and take 58 ms. What is left is the
  microcontrollers' programs, and recording 250 signals at each of 168 000 time points.
- **The keypad and the LM35 gain almost nothing.** Their displays tie most of the circuit
  into one large part, which never rests.
- **The results are as accurate as before.** Against a reference with `reltol=1e-6` and
  steps of at most 1 µs, over 2 to 12 ms of each circuit, the largest error and the
  root mean square of the errors, of the voltages and of the currents, are the same before
  and after to three digits. (In the ESP32's, whose currents are off by 0.1 nA at most, the
  errors of the currents are smaller now.)

## Chips stopped less often (Phase 21)

The solver takes many short steps after every edge, and each used to cost a chip more than
the instructions in it. With the Mega's LCD, its instructions took 0.26 s of a run of 0.5 s,
and the chip 0.55 s. Three changes, measured as in the last
section, but the best of 4 runs:

| Circuit | Before | Now | Ratio |
| --- | ---: | ---: | ---: |
| Mega and Uno example, 0.5 s | 438 ms | 419 ms | 1.05 |
| Mega with an LCD on I2C, 0.5 s | 1405 ms | 1065 ms | 1.3 |
| ESP32 with an LCD on I2C, 0.08 s | 3003 ms | 2141 ms | 1.4 |
| Keypad and display, 0.5 s | 570 ms | 575 ms | 1.0 |
| LM35 and display, 0.5 s | 1059 ms | 1060 ms | 1.0 |

- **Copies of a chip at least 4 µs apart**, not one at each step: 14 000 instead of 76 000 on the
  Mega, 9 700 instead of 176 000 on the ESP32, where they had taken
  0.5 s. A snapshot between two is the first of them and the calls made to the chip since.
- **The AVR's fast path runs up to an edge it knows of** on a pin of its serial interfaces.
  It used to stop as soon as one was known, however far ahead.
- **A time point reads only the watches that can have changed** (see
  [Independent parts](architecture.md#independent-parts)): 86 pins of a Mega were compared
  with their thresholds at each of 168 000 points.
- **Nothing else changes**: every voltage and every current at every time point of the five
  runs is the same as before to the last digit saved, and so is every event.
- **Tried and left out**: solving a step first and running the chip over it after, told when
  its inputs cross. The Mega went back to a snapshot as often (14 220 times), since the
  instruction under way at an I2C edge has already read the pin, and the run took as long.

## Stored waveforms (Phase 21)

What a part does after an edge is solved once, stored, and played again at the next edge like
it (see [Stored waveforms](architecture.md#stored-waveforms)). The time of the whole command, the best of
5 runs, against the version of the last section:

| Circuit | Before | Now | Ratio |
| --- | ---: | ---: | ---: |
| Mega and Uno example, 0.5 s | 424 ms | 360 ms | 1.2 |
| Mega with an LCD on I2C, 0.5 s | 1059 ms | 779 ms | 1.4 |
| ESP32 with an LCD on I2C, 0.08 s | 2161 ms | 1115 ms | 1.9 |
| Keypad and display, 0.5 s | 578 ms | 576 ms | 1.0 |
| LM35 and display, 0.5 s | 1063 ms | 1073 ms | 1.0 |

- **Few waveforms do all the work**: 11 are solved for the Mega and the Uno, and played 1 570
  times.
- **The first moments cost more**: each waveform is solved once, in finer steps. The slowest
  20 ms of the Mega and Uno run, its first, took 16 ms before and takes 20 ms now.
- **The keypad and the LM35 gain nothing**: the large part their displays make is not
  played from waveforms.
- **The results are as accurate as before, or more.** Against a reference with `reltol=1e-6` and
  steps of at most 1 µs, over a few milliseconds of each circuit, read off straight lines
  between the recorded points, the root mean square of the errors is:

| Circuit | Voltages, before | Now | Currents, before | Now |
| --- | ---: | ---: | ---: | ---: |
| Mega and Uno | 299 µV | 11.7 µV | 8.71 µA | 0.21 µA |
| Mega with an LCD | 68.2 µV | 38.5 µV | 28.9 nA | 13.5 nA |
| ESP32 with an LCD | 11.9 nV | 11.4 nV | 1.13 pA | 1.07 pA |
| Keypad, LM35 | | the same | | the same |

- **The events are the same**, in the same order and at the same times, but for the ESP32's:
  they move by up to 8 µs. They did before too: by up to 18 µs when only the largest time step was
  changed, because its two cores took turns where the solver stopped. ([Not any
  more](#faster-chips-phase-21).)
- **Finer steps cost little here.** With a truncation error held 500 times smaller than
  `trtol` asks, the average of a PWM through a filter as slow as its period was 1.5 mV off, the
  common steps' 0.8 mV. Held 4000 times smaller it is 0.2 mV off, and the runs take
  as long.

## The window while a slow circuit runs (Phase 21)

A faster engine first made the window worse. It hands over 200 000 points a second and more, each with
the values of 100 signals or more, and the thread that draws the window also stored them: with an
LCD on a Mega it drew 3 to 13 frames a second, and one of the ESP32's frames took 3.4 s. A click
waited for the end of a piece of the run, up to 1.2 s; it could before this phase too. Now the
storing is done mostly on other threads, and a piece ends with the step under way after 5 ms (see
[Live runs from the window](architecture.md#live-runs-from-the-window)).

- **A signal is stored only when it changes.** In the two LCD circuits over nine values in ten
  repeated the one before. It changes no result: every signal reads the same at every recorded time.
- **What was played from a stored waveform is not written out.** The run keeps which waveform played
  and when, and the window works out the points it draws. (A batch run still writes every point of every
  signal: most of the time of the ESP32's runs above goes there.)
- **Old points are merged as they come** once a long run has been thinned. Before, the tables were
  written again several times a second, about 200 MB, and that slowed the run itself.

[Real time](#real-time-phase-21) has the speeds.

## Faster chips (Phase 21)

Each chip on its own, the best of 5 runs of the same program for the AVR, one of 3 equal ones for the ESP32:

| Program | Before | Now |
| --- | ---: | ---: |
| ATmega328P, two-wire master | 12.4× real time | 22.4× |
| ATmega328P, `fade` (PWM) | 8.5× | 12.3× |
| ATmega328P, `blink` | 9.3× | 13.1× |
| ESP32, a sketch that never sleeps | 0.5× | 1.8× |

- **The AVR goes on through events** that do not change a pin, and takes a loop that only waits, for a
  bus say, in one go. Every change of a pin and every event is the same as before.
- **The ESP32 runs decoded blocks**, and takes waiting loops in one go too. A sketch whose
  `loop()` only asks two serial ports for bytes runs 18 times faster than real time.
- **The ESP32's cores take turns by the chip's own state.** They used to by where the solver stopped, so
  the time step could move an event by up to 18 µs. Now it cannot. The events are in the same order as
  before this change, at times up to 9 µs away from the old ones.

## Trails of large parts (Phase 21)

The displays of the keypad and the LM35 are one large part, too large for stored waveforms. Its last
solution after the same edge now helps with the next (see
[Trails of large parts](architecture.md#trails-of-large-parts)).

The time steps are not the same as without trails, so the results differ in their last digits. Each
circuit was run with 15 values of `trtol` from 6.6 to 7.4, and compared with a strict run. The median of the
largest voltage error is 33 mV with trails and 38 mV without for the LM35, and 94 mV and 121 mV for the
keypad. These are the errors at the steepest edges; the root mean square is about equal.

## Real time (Phase 21)

The aim of the phase: a circuit with a microcontroller plays at real time, and no accuracy is lost for it.
Live, without a window open (the window's own work and egui's at 1920×1080, not the drawing by the
GPU), seconds 2 to 12, on the laptop on its adaptor with nothing else at work:

| Circuit | Speed, before the phase | Now | Waiting for the clock | Typical frame | Slowest frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Mega and Uno example | 0.88 | 1.00 | 71 % | 2 ms | 5 ms |
| Mega with an LCD on I2C | 0.26 | 1.00 | 67 % | 2 ms | 6 ms |
| ESP32 with an LCD on I2C | 0.02 | 1.00 | 20 % | 3 ms | 7 ms |
| Keypad and display, no key pressed | 0.91 | 1.00 | 43 % | 3 ms | 48 ms |
| Keypad and display, four digits lit | | 1.00 | 41 % | 3 ms | 14 ms |
| LM35 and display | 0.40 | 1.00 | 19 % | 5 ms | 14 ms |

- **The ESP32's start is the hardest moment.** It falls about 0.15 s behind in the first two seconds and
  makes most of it up. A run makes up at most a quarter of a second.
- **It is real time on this laptop, for these circuits.** "Waiting for the clock" is the room that is
  left. A slower computer, or a larger circuit whose voltages all move, still plays slower. So does the
  laptop when other programs keep it busy: with one at work the ESP32's circuit went at 0.6 to 0.9.

The whole command, the best of 3 runs, against the version before the phase:

| Circuit | Before | Now | Ratio |
| --- | ---: | ---: | ---: |
| Mega and Uno example, 0.5 s | 642 ms | 303 ms | 2.1 |
| Mega with an LCD on I2C, 0.5 s | 2250 ms | 483 ms | 4.7 |
| ESP32 with an LCD on I2C, 0.08 s | 6464 ms | 1000 ms | 6.5 |
| Keypad and display, 0.5 s | 601 ms | 429 ms | 1.4 |
| LM35 and display, 0.5 s | 1133 ms | 563 ms | 2.0 |
