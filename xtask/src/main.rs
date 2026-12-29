//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! - `bench [criterion options]`: run the benchmarks and print a Markdown table.
//! - `check [--quick] [--reviewed] [--base <ref>]`: everything a change must pass before
//!   it is committed.
//! - `check-docs`: check that every relative link of the Markdown files leads to a
//!   file and a heading that exist (also a test, so `cargo test` checks it).
//! - `package [--msi]`: the files of a release, on Windows; nothing is published.
//! - `regen-arduino`: record arduino-cli's outputs on our sketches, in the Docker image
//!   of `tools/arduino`, for the tests that parse them (`crates/simf-mcu/tests/arduino`).
//! - `test-arduino`: run the tests that need arduino-cli, in that image.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};

mod arduino;
mod bench;
mod check;
mod docs;
mod package;

const USAGE: &str =
    "usage: cargo xtask <bench [options] | check [options] | check-docs | package [--msi] | regen-arduino | test-arduino>

  bench            run the benchmarks of simf-bench (criterion's output on stderr) and
                   print a Markdown table of the results on stdout; options go to
                   criterion, such as --quick or a name filter
  check            look at the change, then run every check it must pass before a commit:
                   format, lint, documentation, tests, the oldest Rust versions
                   --quick       without the tests and the oldest Rust versions
                   --reviewed    a person has read the files that a build executes
                   --base <ref>  compare with this branch or commit, not origin/main
  check-docs       check the links of the Markdown files: files and headings
  package          the files of a release in target/package/release, on Windows; nothing is
                   published
                   --msi         the installer too: needs WiX 7 (`wix`)
  regen-arduino    record arduino-cli's outputs on the sketches of
                   crates/simf-mcu/tests/arduino, in tools/arduino's Docker image
  test-arduino     run the tests that need arduino-cli in that image (they fail there
                   instead of being skipped)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("bench") => bench::run(&workspace_root(), &args[1..]),
        Some("check") => check::run(&workspace_root(), &args[1..]),
        Some("check-docs") => check_docs(),
        Some("package") => package::run(&workspace_root(), &args[1..]),
        Some("regen-arduino") if args.len() == 1 => arduino::regen(&workspace_root()),
        Some("test-arduino") if args.len() == 1 => arduino::test(&workspace_root()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Prints every broken link of the documentation.
fn check_docs() -> Result<bool> {
    let problems = docs::check(&workspace_root());
    for problem in &problems {
        eprintln!("{problem}");
    }
    if problems.is_empty() {
        println!("every link of the documentation resolves");
    }
    Ok(problems.is_empty())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
        .to_path_buf()
}

/// A folder's absolute path as Docker takes it for a bind mount (on Windows, without
/// the `\\?\` prefix that canonicalizing adds).
fn host_path(path: &Path) -> Result<String> {
    let full = fs::canonicalize(path).with_context(|| format!("finding {}", path.display()))?;
    let text = full.to_string_lossy();
    Ok(text.strip_prefix(r"\\?\").unwrap_or(&text).to_string())
}
