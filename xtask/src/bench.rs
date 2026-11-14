//! `cargo xtask bench`: runs the benchmarks of `simf-bench` and summarizes them as a
//! Markdown table.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use anyhow::{Context, Result};

/// One benchmark's result, as criterion stored it.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchResult {
    /// `group` or `group/function`.
    pub name: String,
    /// The size parameter: the `n` of a generated circuit, or the number of unknowns
    /// of a solver benchmark.
    pub size: String,
    /// Mean time per run, in nanoseconds.
    pub mean_ns: f64,
}

/// Runs `cargo bench -p simf-bench -- <args>` with its output on stderr, then prints
/// the table of every benchmark that ran on stdout. `--quick` in `args` makes
/// criterion take fewer samples.
pub fn run(root: &Path, args: &[String]) -> Result<bool> {
    let started = SystemTime::now();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(root)
        .args(["bench", "-p", "simf-bench", "--"])
        .args(args)
        // Keep stdout for the table, so it can be redirected to a file.
        .stdout(std::io::stderr())
        .status()
        .context("running cargo bench")?;
    if !status.success() {
        return Ok(false);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let results = read_results(&target.join("criterion"), started)?;
    print!("{}", render_table(&results));
    let scaling = render_scaling(&results);
    if !scaling.is_empty() {
        print!("\n`.step` runs by thread count:\n\n{scaling}");
    }
    Ok(true)
}

/// Every result under `dir` (criterion's output folder) written at or after `since`,
/// in the order the benchmarks ran.
pub fn read_results(dir: &Path, since: SystemTime) -> Result<Vec<BenchResult>> {
    let mut found = Vec::new();
    collect(dir, since, &mut found)?;
    found.sort_by_key(|(time, _)| *time);
    Ok(found.into_iter().map(|(_, result)| result).collect())
}

fn collect(
    dir: &Path,
    since: SystemTime,
    found: &mut Vec<(SystemTime, BenchResult)>,
) -> Result<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        // criterion keeps the latest run of each benchmark in `new/`.
        if path.file_name().is_some_and(|n| n == "new") {
            let estimates = path.join("estimates.json");
            let Ok(modified) = fs::metadata(&estimates).and_then(|m| m.modified()) else {
                continue;
            };
            if modified >= since {
                let result = parse(
                    &fs::read_to_string(path.join("benchmark.json"))?,
                    &fs::read_to_string(&estimates)?,
                )
                .with_context(|| format!("reading {}", path.display()))?;
                found.push((modified, result));
            }
        } else {
            collect(&path, since, found)?;
        }
    }
    Ok(())
}

/// One result from criterion's `benchmark.json` and `estimates.json`.
pub fn parse(benchmark: &str, estimates: &str) -> Result<BenchResult> {
    let benchmark: serde_json::Value = serde_json::from_str(benchmark)?;
    let estimates: serde_json::Value = serde_json::from_str(estimates)?;
    let text = |key: &str| benchmark[key].as_str().map(str::to_string);
    let group = text("group_id").context("no group_id")?;
    let name = match text("function_id") {
        Some(function) => format!("{group}/{function}"),
        None => group,
    };
    Ok(BenchResult {
        name,
        size: text("value_str").unwrap_or_default(),
        mean_ns: estimates["mean"]["point_estimate"]
            .as_f64()
            .context("no mean estimate")?,
    })
}

/// A Markdown table of the results.
pub fn render_table(results: &[BenchResult]) -> String {
    let mut table = String::from("| Benchmark | Size | Mean time |\n| --- | ---: | ---: |\n");
    for r in results {
        table.push_str(&format!(
            "| {} | {} | {} |\n",
            r.name,
            r.size,
            duration(r.mean_ns)
        ));
    }
    table
}

/// The name of the benchmark of `.step` runs on 1 to 16 threads.
const SCALING: &str = "step_scaling/threads";

/// A Markdown table of how the runs of a `.step` scale with the number of threads:
/// the speedup over one thread, and the efficiency (speedup per thread). Empty unless
/// the one-thread time was measured.
pub fn render_scaling(results: &[BenchResult]) -> String {
    let runs: Vec<&BenchResult> = results.iter().filter(|r| r.name == SCALING).collect();
    let Some(one) = runs.iter().find(|r| r.size == "1") else {
        return String::new();
    };
    let mut table = String::from(
        "| Threads | Mean time | Speedup | Efficiency |\n| ---: | ---: | ---: | ---: |\n",
    );
    for r in runs.iter() {
        let threads: f64 = r.size.parse().unwrap_or(f64::NAN);
        let speedup = one.mean_ns / r.mean_ns;
        table.push_str(&format!(
            "| {} | {} | {speedup:.2} | {:.0} % |\n",
            r.size,
            duration(r.mean_ns),
            100.0 * speedup / threads
        ));
    }
    table
}

/// A time in nanoseconds with three significant digits and a suitable unit.
pub fn duration(ns: f64) -> String {
    let (value, unit) = if ns >= 1e9 {
        (ns / 1e9, "s")
    } else if ns >= 1e6 {
        (ns / 1e6, "ms")
    } else if ns >= 1e3 {
        (ns / 1e3, "µs")
    } else {
        (ns, "ns")
    };
    let decimals = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    format!("{value:.decimals$} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_have_three_significant_digits() {
        assert_eq!(duration(273.96e3), "274 µs");
        assert_eq!(duration(2.709e6), "2.71 ms");
        assert_eq!(duration(76.168e6), "76.2 ms");
        assert_eq!(duration(1.6345e9), "1.63 s");
        assert_eq!(duration(950.0), "950 ns");
    }

    #[test]
    fn results_come_from_criterion_json() {
        let benchmark = r#"{"group_id":"grid_op","function_id":null,"value_str":"10",
            "throughput":null,"full_id":"grid_op/10","directory_name":"grid_op/10","title":"grid_op/10"}"#;
        let estimates = r#"{"mean":{"confidence_interval":{"confidence_level":0.95,
            "lower_bound":272320.0,"upper_bound":280500.0},"point_estimate":273960.0,"standard_error":1.0}}"#;
        let result = parse(benchmark, estimates).unwrap();
        assert_eq!(
            result,
            BenchResult {
                name: "grid_op".into(),
                size: "10".into(),
                mean_ns: 273960.0
            }
        );
        let named = benchmark.replace(r#""function_id":null"#, r#""function_id":"grid""#);
        assert_eq!(parse(&named, estimates).unwrap().name, "grid_op/grid");
        assert_eq!(
            render_table(&[result]),
            "| Benchmark | Size | Mean time |\n| --- | ---: | ---: |\n| grid_op | 10 | 274 µs |\n"
        );
    }

    #[test]
    fn the_step_scaling_gets_a_speedup_table() {
        let result = |threads: &str, mean_ns: f64| BenchResult {
            name: "step_scaling/threads".into(),
            size: threads.into(),
            mean_ns,
        };
        let other = BenchResult {
            name: "grid_op".into(),
            size: "10".into(),
            mean_ns: 1.0,
        };
        let results = [
            result("1", 800e6),
            other,
            result("2", 410e6),
            result("8", 125e6),
        ];
        assert_eq!(
            render_scaling(&results),
            "| Threads | Mean time | Speedup | Efficiency |\n| ---: | ---: | ---: | ---: |\n\
             | 1 | 800 ms | 1.00 | 100 % |\n\
             | 2 | 410 ms | 1.95 | 98 % |\n\
             | 8 | 125 ms | 6.40 | 80 % |\n"
        );
        // Without the one-thread time there is nothing to compare with.
        assert_eq!(render_scaling(&results[1..]), "");
    }
}
