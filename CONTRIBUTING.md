# Contributing to SimF

Thanks for helping. This file covers the workflow; the design is described in
[docs/src/architecture.md](docs/src/architecture.md).

## Before you open a pull request

One command runs every check:

```sh
cargo xtask check
```

It first looks at your change: secrets, vendor or compiled files, tests switched off. Then
it runs the formatter, clippy, the documentation, every test (they also check that every
relative link of the Markdown files leads somewhere), and the oldest Rust versions it
supports: the `rust-version` of `Cargo.toml` (1.88), and 1.95 for the window, which eframe
0.37 needs. It says what it could not check. `cargo xtask check --quick` leaves out the
tests and the old versions, for while you work.

If your change touches what a build executes (`build.rs`, `Cargo.toml`, `Cargo.lock`,
`.cargo/`, `rust-toolchain`), the command stops before the checks. Read those changes, and
then run it again with `--reviewed`.

**On somebody else's branch, read the whole change first** (`git diff`), before any cargo
command, this one included. Building and testing a change runs its code, and
`cargo xtask check` cannot protect you from that: cargo builds `xtask` from that same branch
before the look begins.

`simf-core` is optimized even in debug builds (see `Cargo.toml`), which makes the
tests about 15 times faster; comment that out to step through it in a debugger.

## Using AI

SimF itself is [made with AI](README.md#made-with-ai), and you may use AI to contribute:

- **Say so** in the pull request, with the tool and what you used it for.
- **You are the author.** Read every line, understand it, and be able to explain it. A pull
  request that its sender cannot explain is closed.
- **Your agent follows [AGENTS.md](AGENTS.md)**: what it may do, what it must ask you first,
  and what it must never do. Many tools read that file by themselves; Claude Code does
  through `CLAUDE.md`.
- **Check before you commit.** In Claude Code, ask for the `contribution-check` agent: it
  reads your change, runs `cargo xtask check` and reports, and it is told to change nothing.
  With other tools, run the command yourself.
- Issues and reviews may use AI too, but check that what they say is true first.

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
