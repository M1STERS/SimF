//! `simf`: run SPICE netlists from the command line.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use simf_core::{AnalysisKind, Dataset};

mod format;

/// Largest sweep that is printed as a table; longer results should be saved to a file.
const MAX_PRINTED_POINTS: usize = 60;

#[derive(Debug, Parser)]
#[command(name = "simf", version, about = "SimF electronics simulator")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Simulate a SPICE netlist and print the results.
    Run {
        /// The netlist file. The first line is the title, as in SPICE.
        netlist: PathBuf,
        /// Save the results as an LTspice-compatible .raw file.
        #[arg(long, value_name = "FILE")]
        raw: Option<PathBuf>,
        /// Save the results as CSV.
        #[arg(long, value_name = "FILE")]
        csv: Option<PathBuf>,
        /// Do not print result tables.
        #[arg(short, long)]
        quiet: bool,
        /// A folder to look in for files the netlist includes (`.include`, `.lib`) that
        /// are not next to it, such as models downloaded from component vendors. Can be
        /// given several times.
        #[arg(long = "lib", value_name = "DIR")]
        libraries: Vec<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Run {
            netlist,
            raw,
            csv,
            quiet,
            libraries,
        } => run(&netlist, raw.as_deref(), csv.as_deref(), quiet, &libraries),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    path: &Path,
    raw: Option<&Path>,
    csv: Option<&Path>,
    quiet: bool,
    libraries: &[PathBuf],
) -> Result<()> {
    let netlist = simf_netlist::parse_file_with_libraries(path, libraries)
        .with_context(|| path.display().to_string())?;
    let simulation =
        simf_netlist::simulate(&netlist).with_context(|| path.display().to_string())?;
    for warning in &simulation.warnings {
        eprintln!("warning: {warning}");
    }
    let datasets = simulation.datasets;

    let title = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    for (index, dataset) in datasets.iter().enumerate() {
        if !quiet {
            if index > 0 {
                println!();
            }
            print_dataset(dataset);
        }
        if let Some(raw) = raw {
            let target = output_path(raw, dataset.analysis, datasets.len());
            let plot = simf_io::RawPlot::from_dataset(dataset, &title);
            simf_io::write_raw_file(&plot, &target)
                .with_context(|| format!("cannot write {}", target.display()))?;
        }
        if let Some(csv) = csv {
            let target = output_path(csv, dataset.analysis, datasets.len());
            let file = File::create(&target)
                .with_context(|| format!("cannot write {}", target.display()))?;
            let mut writer = BufWriter::new(file);
            simf_io::csv::write_csv(dataset, &mut writer)
                .and_then(|()| writer.flush())
                .with_context(|| format!("cannot write {}", target.display()))?;
        }
    }
    Ok(())
}

/// With several analyses, `out.raw` becomes `out.op.raw`, `out.dc.raw`...
fn output_path(base: &Path, analysis: AnalysisKind, analyses: usize) -> PathBuf {
    if analyses == 1 {
        return base.to_path_buf();
    }
    let tag = match analysis {
        AnalysisKind::OperatingPoint => "op",
        AnalysisKind::DcSweep => "dc",
        AnalysisKind::Transient => "tran",
        AnalysisKind::Ac => "ac",
    };
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let name = match base.extension() {
        Some(ext) => format!("{stem}.{tag}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{tag}"),
    };
    base.with_file_name(name)
}

fn print_dataset(dataset: &Dataset) {
    match dataset.analysis {
        AnalysisKind::OperatingPoint => {
            println!("Operating point");
            let width = dataset
                .signals
                .iter()
                .map(|s| s.name.len())
                .max()
                .unwrap_or(0);
            for signal in &dataset.signals {
                println!(
                    "  {:<width$}  {}",
                    signal.name,
                    format::engineering(signal.values[0], signal.kind.unit())
                );
            }
        }
        _ => {
            println!(
                "{} ({} points)",
                dataset.analysis.plot_name(),
                dataset.len()
            );
            if dataset.len() > MAX_PRINTED_POINTS {
                println!("  too many points to print; save them with --raw or --csv");
                return;
            }
            let columns: Vec<_> = dataset.axis.iter().chain(&dataset.signals).collect();
            // A complex signal (AC analysis) is shown as its magnitude and its phase.
            let cell = |signal: &simf_core::Signal, p: usize| {
                if signal.is_complex() {
                    let value = signal.complex(p);
                    format!(
                        "{} @ {:.2} deg",
                        format::engineering(value.norm(), signal.kind.unit()),
                        value.arg().to_degrees()
                    )
                } else {
                    format::engineering(signal.values[p], signal.kind.unit())
                }
            };
            let cells: Vec<Vec<String>> = (0..dataset.len())
                .map(|p| columns.iter().map(|s| cell(s, p)).collect())
                .collect();
            let widths: Vec<usize> = columns
                .iter()
                .enumerate()
                .map(|(c, s)| {
                    cells
                        .iter()
                        .map(|row| row[c].len())
                        .chain([s.name.len()])
                        .max()
                        .unwrap_or(0)
                })
                .collect();
            let header: Vec<String> = columns
                .iter()
                .zip(&widths)
                .map(|(s, w)| format!("{:>w$}", s.name))
                .collect();
            println!("  {}", header.join("  "));
            for row in cells {
                let line: Vec<String> = row
                    .iter()
                    .zip(&widths)
                    .map(|(v, w)| format!("{v:>w$}"))
                    .collect();
                println!("  {}", line.join("  "));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_paths_get_an_analysis_tag_when_needed() {
        let base = Path::new("out/results.raw");
        assert_eq!(
            output_path(base, AnalysisKind::DcSweep, 1),
            PathBuf::from("out/results.raw")
        );
        assert_eq!(
            output_path(base, AnalysisKind::DcSweep, 2),
            PathBuf::from("out/results.dc.raw")
        );
        assert_eq!(
            output_path(Path::new("data"), AnalysisKind::OperatingPoint, 2),
            PathBuf::from("data.op")
        );
    }
}
