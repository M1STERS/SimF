# Contributing to SimF

Thanks for helping. This file covers the workflow; the design is described in
[docs/src/architecture.md](docs/src/architecture.md).

## Before you open a pull request

Run the same checks as CI:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`cargo test` also checks that every relative link of the Markdown files leads to a
file and a heading that exist (`cargo xtask check-docs` runs that check alone). CI
also builds the workspace with the oldest Rust it supports, the `rust-version` of
`Cargo.toml` (1.88), apart from the GUI: `cargo +1.88 check --workspace --exclude
simf-gui --all-targets --locked`; and the GUI with its own, 1.95 (eframe 0.37 needs it):
`cargo +1.95 check -p simf-gui --all-targets --locked`.

`simf-core` is optimized even in debug builds (see `Cargo.toml`), which makes the
tests about 15 times faster; comment that out to step through it in a debugger.

## Ground rules

- **Correctness first.** A feature is done when its results are right, not when it
  compiles. New analyses and devices need a test against a closed-form solution, their
  published equations or a datasheet, as well as unit tests.
- **Follow SPICE conventions** for names and signs, so netlists and plots carry over between simulators: a device current is positive when it flows from the device's first node,
  through the device, to its second node.
- **Errors are for people.** Name the device, node or netlist line involved and say
  what to change. Avoid bare "singular matrix" messages when a topology check can
  explain the problem.
- **No `unsafe`** (denied workspace-wide). If you think something needs it, open an
  issue first.
- Keep crates focused: the engine (`simf-core`) must not depend on file formats or user
  interfaces.

## Adding a test circuit

1. Create `tests/circuits/<name>/circuit.cir`. The first line is the title. The tests
   that run every circuit find it on their own: they check that the window and the
   command line give the same results, and that watching a run changes nothing.
2. Where the circuit has a closed-form solution, check it in
   `crates/simf-netlist/tests/analytic.rs`.

## Changes that affect speed

Run `cargo xtask bench` before and after the change; criterion reports the difference
for each benchmark. `simf run --stats <netlist>` shows where the time of one
simulation goes. See [docs/src/performance.md](docs/src/performance.md).

## Licensing of contributions

SimF is licensed under GPL-3.0-or-later. By submitting a contribution you agree that it
is distributed under the same license.
