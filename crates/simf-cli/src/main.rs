//! `simf`: run SPICE netlists from the command line.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use simf_core::{AnalysisKind, Dataset, SolverKind};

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
    Run(RunArgs),
    /// List the component files a netlist in this folder can use, or show one.
    Components(ComponentsArgs),
}

#[derive(Debug, Args)]
struct ComponentsArgs {
    /// A component to show: its pins and parameters.
    name: Option<String>,
    /// A folder to look in after the working folder, as with `simf run --lib`. Can be
    /// given several times.
    #[arg(long = "lib", value_name = "DIR")]
    libraries: Vec<PathBuf>,
}

#[derive(Debug, Args)]
struct RunArgs {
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
    /// A folder to look in for files the netlist includes (`.include`, `.lib`) that are
    /// not next to it, such as models downloaded from component vendors. Can be given
    /// several times.
    #[arg(long = "lib", value_name = "DIR")]
    libraries: Vec<PathBuf>,
    /// Print how much work the simulation did (iterations, factorizations) and where
    /// the time went, after the results.
    #[arg(long)]
    stats: bool,
    /// Print the rules of components that fired in each analysis: when, in a
    /// transient; at which value of the source, in a DC sweep. Also with `--quiet`.
    #[arg(long)]
    events: bool,
    /// The linear solver: `dense`, `sparse`, or `auto` for the engine's choice (today
    /// the sparse one). It changes the speed, not the results.
    #[arg(long, value_name = "SOLVER", default_value = "auto")]
    solver: SolverKind,
    /// How many threads run the steps of a `.step` (default: one per logical core).
    /// The results are the same with any number.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    jobs: Option<u32>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Run(args) => run(&args),
        Command::Components(args) => components(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &RunArgs) -> Result<()> {
    let path = args.netlist.as_path();
    let (raw, csv, quiet) = (args.raw.as_deref(), args.csv.as_deref(), args.quiet);
    let started = Instant::now();
    let netlist = simf_netlist::parse_file_with_libraries(path, &args.libraries)
        .with_context(|| path.display().to_string())?;
    let parsed = started.elapsed();
    let settings = simf_netlist::RunSettings {
        solver: args.solver,
        jobs: args.jobs.map(|n| n as usize),
    };
    let simulation = simf_netlist::simulate_with(&netlist, &settings)
        .with_context(|| path.display().to_string())?;
    let simulated = started.elapsed() - parsed;
    for warning in &simulation.warnings {
        eprintln!("warning: {warning}");
    }

    if !quiet || args.events {
        let stepped = !simulation.steps.is_empty();
        for (r, run) in simulation.runs.iter().enumerate() {
            if stepped {
                if r > 0 {
                    println!();
                }
                println!("Step {}", run.label());
            }
            for (index, dataset) in run.datasets.iter().enumerate() {
                if index > 0 {
                    println!();
                }
                if !quiet {
                    print_dataset(dataset);
                }
                if args.events {
                    if !quiet {
                        println!();
                    }
                    print_events(dataset);
                }
            }
        }
    }

    let title = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let analyses = simulation.runs[0].datasets.len();
    for index in 0..analyses {
        let kind = simulation.runs[0].datasets[index].analysis;
        if let Some(raw) = raw {
            let target = output_path(raw, kind, analyses);
            let plot = raw_plot(&simulation, index, &title)?;
            simf_io::write_raw_file(&plot, &target)
                .with_context(|| format!("cannot write {}", target.display()))?;
        }
        if let Some(csv) = csv {
            let target = output_path(csv, kind, analyses);
            let file = File::create(&target)
                .with_context(|| format!("cannot write {}", target.display()))?;
            let mut writer = BufWriter::new(file);
            let runs: Vec<simf_io::csv::StepRun<'_>> = simulation
                .runs
                .iter()
                .map(|run| (&run.step[..], &run.datasets[index]))
                .collect();
            simf_io::csv::write_csv_runs(&runs, &mut writer)
                .and_then(|()| writer.flush())
                .with_context(|| format!("cannot write {}", target.display()))?;
        }
    }
    if args.stats {
        // On stderr, like the warnings, so the results on stdout stay clean.
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        eprintln!("Statistics");
        eprintln!("{}", simulation.statistics);
        if simulation.runs.len() > 1 {
            eprintln!(
                "  runs               {} (added up above)",
                simulation.runs.len()
            );
        }
        eprintln!("  reading netlist    {:.3} ms", ms(parsed));
        eprintln!("  simulating         {:.3} ms in total", ms(simulated));
    }
    Ok(())
}

/// `simf components [name]`: the components a netlist in the working folder can use,
/// looked up as `simf run` looks them up.
fn components(args: &ComponentsArgs) -> Result<()> {
    let folders = std::iter::once(PathBuf::from("."))
        .chain(args.libraries.iter().cloned())
        .collect();
    let library = simf_components::Library::new(folders);
    let Some(name) = &args.name else {
        let (components, errors) = library.list();
        for error in &errors {
            eprintln!("warning: {error}");
        }
        if components.is_empty() {
            println!(
                "No components (looked in {} and the components shipped with SimF)",
                library
                    .folders()
                    .iter()
                    .map(|f| format!("`{}`", f.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            return Ok(());
        }
        let width = components.iter().map(|c| c.name.len()).max().unwrap_or(0);
        for component in &components {
            let line = format!("{:<width$}  {}", component.name, component.description);
            println!("{}", line.trim_end());
        }
        return Ok(());
    };
    let component = match library.load(name) {
        Some(found) => found?,
        None => anyhow::bail!(
            "there is no component `{name}` (looked for {})",
            library.places(name)
        ),
    };
    print_component(&component);
    Ok(())
}

/// A component's description, file, pins and parameters.
fn print_component(component: &simf_components::ComponentDef) {
    if component.description.is_empty() {
        println!("{}", component.name);
    } else {
        println!("{}: {}", component.name, component.description);
    }
    let from = match &component.origin {
        simf_components::Origin::Shipped => "shipped with SimF".to_string(),
        _ => component.file.clone(),
    };
    println!("  from: {from}");
    let parameters: Vec<String> = component
        .parameters
        .iter()
        .map(|p| format!("[{}={}]", p.name, p.default.text))
        .collect();
    let usage = ["Xname".to_string()]
        .into_iter()
        .chain(component.pins.iter().cloned())
        .chain([component.name.clone()])
        .chain(parameters)
        .collect::<Vec<_>>()
        .join(" ");
    println!("  usage: {usage}");
    println!("  pins: {}", component.pins.join(" "));
    if component.parameters.is_empty() {
        return;
    }
    println!("  parameters:");
    let rows: Vec<[String; 5]> = component
        .parameters
        .iter()
        .map(|p| {
            let range = match (p.min, p.max) {
                (Some(min), Some(max)) => format!("{min} to {max}"),
                (Some(min), None) => format!(">= {min}"),
                (None, Some(max)) => format!("<= {max}"),
                (None, None) => String::new(),
            };
            [
                p.name.clone(),
                p.default.text.clone(),
                p.unit.clone().unwrap_or_default(),
                range,
                p.description.clone().unwrap_or_default(),
            ]
        })
        .collect();
    let header = ["name", "default", "unit", "range", "description"].map(String::from);
    let widths: Vec<usize> = (0..5)
        .map(|c| {
            rows.iter()
                .chain([&header])
                .map(|r| r[c].len())
                .max()
                .unwrap_or(0)
        })
        .collect();
    for row in [&header].into_iter().chain(&rows) {
        let cells: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        println!("    {}", cells.join("  ").trim_end());
    }
}

/// The plot of analysis `index`. With `.step`, the runs follow each other in one
/// stepped plot, as in the files LTspice writes; an operating point then gets the
/// first stepped quantity as its first column, as in LTspice, so that it has an axis.
fn raw_plot(
    simulation: &simf_netlist::Simulation,
    index: usize,
    title: &str,
) -> Result<simf_io::RawPlot> {
    let plot =
        |run: &simf_netlist::Run| simf_io::RawPlot::from_dataset(&run.datasets[index], title);
    let Some(first) = simulation.steps.first() else {
        return Ok(plot(&simulation.runs[0]));
    };
    let joined = simf_io::RawPlot::stepped(simulation.runs.iter().map(plot).collect())?;
    if simulation.runs[0].datasets[index].analysis != AnalysisKind::OperatingPoint {
        return Ok(joined);
    }
    let values = simulation.runs.iter().map(|run| run.step[0].1).collect();
    Ok(joined.with_first_column(ltspice_column(&first.target), values))
}

/// The column LTspice gives a stepped quantity in a stepped operating point: its name
/// in lowercase, and `param`, the source's quantity or the model's type as its type.
fn ltspice_column(target: &simf_netlist::StepTarget) -> simf_io::RawVariable {
    use simf_netlist::StepTarget;
    let (name, kind) = match target {
        StepTarget::Param(name) => (name.clone(), "param".to_string()),
        StepTarget::Source(name) => {
            let current = name.starts_with(['i', 'I']);
            let kind = if current { "current" } else { "voltage" };
            (name.clone(), kind.to_string())
        }
        StepTarget::Model {
            kind, parameter, ..
        } => (parameter.clone(), kind.clone()),
    };
    simf_io::RawVariable {
        name: name.to_ascii_lowercase(),
        kind: kind.to_ascii_lowercase(),
    }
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

/// The rules that fired in an analysis, each with where it fired: its time in a
/// transient, the swept source's value in a DC sweep.
fn print_events(dataset: &Dataset) {
    if dataset.events.is_empty() {
        println!("Events: none");
        return;
    }
    println!("Events");
    let place = |event: &simf_core::Event| match (dataset.analysis, event.sweep) {
        (AnalysisKind::Transient, _) => format::engineering(event.time, "s"),
        (_, Some(value)) => match &dataset.axis {
            Some(axis) => format!(
                "{} = {}",
                axis.name,
                format::engineering(value, axis.kind.unit())
            ),
            None => format::engineering(value, ""),
        },
        // Settling an operating point (of `.op`, or of `.ac`).
        (_, None) => "operating point".to_string(),
    };
    let places: Vec<String> = dataset.events.iter().map(place).collect();
    let width = places.iter().map(String::len).max().unwrap_or(0);
    for (place, event) in places.iter().zip(&dataset.events) {
        println!("  {place:>width$}  {}", event.rule);
    }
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
