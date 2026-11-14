//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! - `bench [criterion options]`: run the benchmarks and print a Markdown table.
//! - `check-docs`: check that every relative link of the Markdown files leads to a
//!   file and a heading that exist (also a test, so `cargo test` checks it).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};

mod bench;
mod docs;

const USAGE: &str =
    "usage: cargo xtask <bench [options] | check-docs | regen-arduino | test-arduino>

  bench            run the benchmarks of simf-bench (criterion's output on stderr) and
                   print a Markdown table of the results on stdout; options go to
                   criterion, such as --quick or a name filter
  check-docs       check the links of the Markdown files: files and headings
  regen-arduino    record arduino-cli's outputs on the sketches of
                   crates/simf-mcu/tests/arduino, in tools/arduino's Docker image
  test-arduino     run the tests that need arduino-cli in that image (they fail there
                   instead of being skipped)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("bench") => bench::run(&workspace_root(), &args[1..]),
        Some("check-docs") => check_docs(),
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

