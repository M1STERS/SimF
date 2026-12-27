//! `simf`: run SPICE netlists from the command line.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use simf_core::{AnalysisKind, Dataset, FourierTable, SignalKind, SolverKind};
use simf_netlist::{ElementKind, McuSpec, arduino, cargo};

mod format;
mod import;
mod models;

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
    /// Compile firmware from source code with arduino-cli and write its `.hex`, for
    /// a board: a netlist's microcontrollers' firmware, or a sketch.
    Build(BuildArgs),
    /// List the component files a netlist in this folder can use, or show one.
    Components(ComponentsArgs),
    /// Print the netlist a schematic (`.simf`) is simulated from, or write it to a file.
    Netlist(NetlistArgs),
    /// Make a schematic (`.simf`) from one drawn in KiCad (`.kicad_sch`).
    Import(import::ImportArgs),
    /// Models published by component vendors, which SimF does not ship: where to get those
    /// SimF's own components need, and adding a file you downloaded.
    Models(models::ModelsArgs),
}

#[derive(Debug, Args)]
struct NetlistArgs {
    /// The schematic (`.simf`).
    schematic: PathBuf,
    /// Write the netlist to this file instead of printing it. Its paths (firmware,
    /// `.include`) stay relative to the schematic's folder.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// A folder to look in for components and included files, as with `simf run --lib`.
    /// Can be given several times.
    #[arg(long = "lib", value_name = "DIR")]
    libraries: Vec<PathBuf>,
}

#[derive(Debug, Args)]
struct BuildArgs {
    /// A netlist or a schematic (`.simf`), whose microcontrollers' firmware is compiled
    /// or built as `simf run` does it; or source code: a sketch folder, a `.ino`, `.cpp`
    /// or `.c` file; or a Cargo project's folder (an ESP32-C3's firmware), which cargo
    /// builds.
    input: PathBuf,
    /// The `.hex` to write, when there is one firmware. By default each is written
    /// beside its source: `blink/blink.ino` and the folder `blink` give `blink/blink.hex`,
    /// `motor.cpp` gives `motor.hex`.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// The board a source given directly is compiled for (its FQBN); by default an
    /// Arduino Uno. A netlist's chips name their own (`board=` on the `X` line).
    #[arg(long, value_name = "FQBN")]
    board: Option<String>,
    /// arduino-cli's program, if SimF does not find it (in SIMF_ARDUINO_CLI, PATH or
    /// the Arduino IDE 2).
    #[arg(long = "arduino-cli", value_name = "PATH")]
    arduino_cli: Option<PathBuf>,
    /// cargo's program, to build an ESP32-C3's firmware given as a Cargo project, if
    /// SimF does not find it (in SIMF_CARGO, PATH or cargo's home).
    #[arg(long = "cargo", value_name = "PATH")]
    cargo: Option<PathBuf>,
    /// A folder to look in for files the netlist includes, as with `simf run --lib`.
    /// Can be given several times.
    #[arg(long = "lib", value_name = "DIR")]
    libraries: Vec<PathBuf>,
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
    /// The netlist file (the first line is the title, as in SPICE), or a schematic
    /// (`.simf`), which is simulated from the netlist `simf netlist` prints (a
    /// schematic with no analysis runs `.tran 0 1`, and says so).
    netlist: PathBuf,
    /// Save the results as an LTspice-compatible .raw file.
    #[arg(long, value_name = "FILE")]
    raw: Option<PathBuf>,
    /// Save the results as CSV.
    #[arg(long, value_name = "FILE")]
    csv: Option<PathBuf>,
    /// Save everything (every run of a `.step`, every analysis, the Fourier tables, the
    /// events and the warnings) in one SimF results file (`.simr`), which the window
    /// opens.
    #[arg(long, value_name = "FILE")]
    simr: Option<PathBuf>,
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
    /// a sparse one that keeps its pivots from one matrix to the next while they suit, where
    /// `sparse` chooses them again each time). It changes the speed, not the results.
    #[arg(long, value_name = "SOLVER", default_value = "auto")]
    solver: SolverKind,
    /// How many threads run the steps of a `.step` (default: one per logical core).
    /// The results are the same with any number.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    jobs: Option<u32>,
    /// arduino-cli's program, to compile a microcontroller's firmware given as source
    /// code, if SimF does not find it (in SIMF_ARDUINO_CLI, PATH or the Arduino IDE 2).
    #[arg(long = "arduino-cli", value_name = "PATH")]
    arduino_cli: Option<PathBuf>,
    /// cargo's program, to build an ESP32-C3's firmware given as a Cargo project, if
    /// SimF does not find it (in SIMF_CARGO, PATH or cargo's home).
    #[arg(long = "cargo", value_name = "PATH")]
    cargo: Option<PathBuf>,
    /// Record the current into a pin of a subcircuit or component instance, written
    /// instance.pin (`--pin-current x1.a` gives `I(X1:a)`). Each gets a 0 V source in
    /// series, as the GUI's probes do. Can be given several times.
    #[arg(long = "pin-current", value_name = "INSTANCE.PIN")]
    pin_currents: Vec<String>,
}

fn main() -> ExitCode {
    let mut cli = Cli::parse();
    // The models the user added are found from any folder, after those the command names.
    let libraries = match &mut cli.command {
        Command::Run(args) => Some(&mut args.libraries),
        Command::Build(args) => Some(&mut args.libraries),
        Command::Components(args) => Some(&mut args.libraries),
        Command::Netlist(args) => Some(&mut args.libraries),
        Command::Import(args) => Some(&mut args.libraries),
        Command::Models(_) => None,
    };
    if let Some(libraries) = libraries {
        libraries.extend(simf_models::models_folder());
    }
    let result = match cli.command {
        Command::Run(args) => run(&args),
        Command::Build(args) => build(&args),
        Command::Components(args) => components(&args),
        Command::Netlist(args) => netlist(&args),
        Command::Import(args) => import::run(&args),
        Command::Models(args) => models::run(&args),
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
    let options = simf_netlist::ParseOptions {
        libraries: args.libraries.clone(),
        firmware: arduino::Settings {
            cli: args.arduino_cli.clone(),
            ..arduino::Settings::default()
        },
        cargo: cargo::Settings {
            cargo: args.cargo.clone(),
            ..cargo::Settings::default()
        },
        pin_currents: args.pin_currents.clone(),
        ..simf_netlist::ParseOptions::default()
    };
    let netlist = read_netlist(path, &options, true)?;
    // On stderr, like the warnings: what compiled the firmware, say.
    for note in netlist.notes() {
        eprintln!("note: {note}");
    }
    let parsed = started.elapsed();
    let settings = simf_netlist::RunSettings {
        solver: args.solver,
        jobs: args.jobs.map(|n| n as usize),
        ..simf_netlist::RunSettings::default()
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
            if !quiet {
                for table in &run.fourier {
                    println!();
                    print_fourier(table);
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
            let target = simf_netlist::output_path(raw, kind, analyses);
            let plot = simf_netlist::raw_plot(&simulation, index, &title)?;
            simf_io::write_raw_file(&plot, &target)
                .with_context(|| format!("cannot write {}", target.display()))?;
        }
        if let Some(csv) = csv {
            let target = simf_netlist::output_path(csv, kind, analyses);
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
    let (statistics, runs) = (simulation.statistics, simulation.runs.len());
    if let Some(target) = &args.simr {
        simf_io::write_results_file(&simulation.into_results(title), target)
            .with_context(|| format!("cannot write {}", target.display()))?;
    }
    if args.stats {
        // On stderr, like the warnings, so the results on stdout stay clean.
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        eprintln!("Statistics");
        eprintln!("{statistics}");
        if runs > 1 {
            eprintln!("  runs               {runs} (added up above)");
        }
        eprintln!("  reading netlist    {:.3} ms", ms(parsed));
        eprintln!("  simulating         {:.3} ms in total", ms(simulated));
    }
    Ok(())
}

/// Reads the netlist file `path`, or the schematic `path` through its netlist, as
/// `options` say. A schematic's warnings (pins left unconnected) are printed, and,
/// when it is to be `run`, that it runs the default transient.
fn read_netlist(
    path: &Path,
    options: &simf_netlist::ParseOptions,
    run: bool,
) -> Result<simf_netlist::Netlist> {
    if !simf_schematic::is_schematic(path) {
        return simf_netlist::parse_file_with(path, options)
            .with_context(|| path.display().to_string());
    }
    let schematic =
        simf_schematic::Schematic::load(path).with_context(|| path.display().to_string())?;
    let dir = folder_of(path);
    let catalog = simf_schematic::Catalog::for_folder(&dir, &options.libraries);
    let parsed = simf_schematic::parse(&schematic, &catalog, &dir, &file_name(path), options)
        .with_context(|| path.display().to_string())?;
    for warning in &parsed.generated.warnings {
        eprintln!("warning: {}: {warning}", path.display());
    }
    if run {
        default_note(path, &schematic, "ran");
    }
    Ok(parsed.netlist)
}

/// Says on stderr, like the warnings, that the schematic `path` has no analysis and
/// its netlist has the default transient (which it `did`: ran, wrote).
fn default_note(path: &Path, schematic: &simf_schematic::Schematic, did: &str) {
    if !simf_schematic::has_analysis(schematic) {
        eprintln!(
            "note: {} has no simulation command: {did} {} (the default)",
            path.display(),
            simf_schematic::DEFAULT_TRANSIENT
        );
    }
}

/// The schematic `path` and its netlist, its warnings printed.
fn schematic_netlist(path: &Path, libraries: &[PathBuf]) -> Result<simf_schematic::Generated> {
    let schematic =
        simf_schematic::Schematic::load(path).with_context(|| path.display().to_string())?;
    let catalog = simf_schematic::Catalog::for_folder(&folder_of(path), libraries);
    let generated = simf_schematic::generate(&schematic, &catalog, &file_name(path))
        .map_err(simf_schematic::SchematicError::Schematic)
        .with_context(|| path.display().to_string())?;
    for warning in &generated.warnings {
        eprintln!("warning: {}: {warning}", path.display());
    }
    default_note(path, &schematic, "wrote");
    Ok(generated)
}

/// The folder a file is in: `.` for a bare name.
fn folder_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// A file's name, for titles.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// `simf netlist`: the netlist a schematic is simulated from.
fn netlist(args: &NetlistArgs) -> Result<()> {
    let path = args.schematic.as_path();
    if !simf_schematic::is_schematic(path) {
        bail!(
            "`{}` is not a schematic: `simf netlist` reads `.simf` files",
            path.display()
        );
    }
    let generated = schematic_netlist(path, &args.libraries)?;
    match &args.output {
        None => print!("{}", generated.text),
        Some(target) => {
            std::fs::write(target, &generated.text)
                .with_context(|| format!("cannot write {}", target.display()))?;
            println!("wrote {}", target.display());
        }
    }
    Ok(())
}

/// `simf build`: compiles firmware and writes its `.hex` (an ESP32's `.merged.bin`, the
/// whole flash), beside its source or where
/// `-o` says, so that a board runs the very program SimF runs.
fn build(args: &BuildArgs) -> Result<()> {
    let input = args.input.as_path();
    let settings = arduino::Settings {
        cli: args.arduino_cli.clone(),
        ..arduino::Settings::default()
    };
    let cargo_settings = cargo::Settings {
        cargo: args.cargo.clone(),
        ..cargo::Settings::default()
    };
    if input.join("Cargo.toml").is_file() {
        if args.board.is_some() || args.output.is_some() {
            bail!(
                "--board and -o are for source code compiled with arduino-cli; cargo writes a Cargo project's programs in its `target` folder"
            );
        }
        let programs = cargo_settings
            .builder()
            .and_then(|builder| builder.build(input))
            .with_context(|| input.display().to_string())?;
        for program in programs {
            println!("built `{}`: {}", program.name, program.elf.display());
        }
        return Ok(());
    }
    if arduino::is_source(input) {
        let board = args.board.as_deref().unwrap_or(simf_netlist::DEFAULT_BOARD);
        let compiled = arduino::Compiler::new(&settings)
            .and_then(|compiler| compiler.compile(input, board))
            .with_context(|| input.display().to_string())?;
        eprintln!(
            "note: compiled `{}` {}",
            input.display(),
            compiled.summary()
        );
        let (file, extension) = product(&compiled);
        let target = args
            .output
            .clone()
            .unwrap_or_else(|| beside(input, extension));
        write_program(&file, &target)?;
        return Ok(());
    }
    if args.board.is_some() {
        bail!(
            "--board is for source code given directly; a netlist's chips name their own board, with `board=` on their `X` line"
        );
    }
    let options = simf_netlist::ParseOptions {
        libraries: args.libraries.clone(),
        firmware: settings,
        cargo: cargo_settings,
        ..simf_netlist::ParseOptions::default()
    };
    let netlist = read_netlist(input, &options, false)?;
    for note in netlist.notes() {
        eprintln!("note: {note}");
    }
    // Each firmware once: a build, whose `.hex` is its own (a source and a board), and
    // the source it is written beside.
    let mut built: Vec<(PathBuf, &arduino::Build)> = Vec::new();
    let mut chips = 0;
    for element in &netlist.elements {
        let ElementKind::Mcu(spec) = &element.kind else {
            continue;
        };
        chips += 1;
        let source = match &**spec {
            McuSpec::Avr { firmware, .. } => firmware.path(),
            McuSpec::Esp32 { firmware, .. } => firmware.path(),
            McuSpec::Esp32c3 { firmware, .. } => {
                // cargo built it as the netlist was read, its ELF in the project's
                // `target` folder.
                match firmware.bin() {
                    Some(bin) => println!(
                        "{} runs `{}`, the program `{bin}` of `{}`, which cargo built",
                        element.name,
                        firmware.elf().display(),
                        firmware.path().display()
                    ),
                    None => println!(
                        "{} runs `{}`, which needs no build",
                        element.name,
                        firmware.path().display()
                    ),
                }
                continue;
            }
        };
        match spec.compiled() {
            None => println!(
                "{} runs `{}`, which needs no build",
                element.name,
                source.display()
            ),
            Some((_, compiled)) => {
                if !built.iter().any(|(_, b)| b.hex == compiled.hex) {
                    built.push((source.to_path_buf(), compiled));
                }
            }
        }
    }
    if chips == 0 {
        bail!(
            "`{}` has no microcontroller to build firmware for",
            input.display()
        );
    }
    if args.output.is_some() && built.len() != 1 {
        bail!(
            "-o names one file, but the netlist has {} firmwares to build: leave it out to write each beside its source",
            built.len()
        );
    }
    let targets: Vec<PathBuf> = built
        .iter()
        .map(|(source, build)| {
            let extension = product(build).1;
            args.output
                .clone()
                .unwrap_or_else(|| beside(source, extension))
        })
        .collect();
    // Two programs for one file: a source compiled for two boards.
    let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    for (k, target) in targets.iter().enumerate() {
        if let Some(j) = targets[..k]
            .iter()
            .position(|t| absolute(t) == absolute(target))
        {
            bail!(
                "`{}` is compiled for two boards ({} and {}), whose programs would both be written to {}: build each board's from a netlist of its own",
                built[k].0.display(),
                built[j].1.board,
                built[k].1.board,
                target.display()
            );
        }
    }
    for ((_, compiled), target) in built.iter().zip(&targets) {
        write_program(&product(compiled).0, target)?;
    }
    Ok(())
}

/// The file of `build` that holds the program, and its extension: the `.hex`, or an
/// ESP32's whole flash.
fn product(build: &arduino::Build) -> (PathBuf, &'static str) {
    if build.mcu.as_deref().is_some_and(|m| m.starts_with("esp")) {
        (build.flash_image(), "merged.bin")
    } else {
        (build.hex.clone(), "hex")
    }
}

/// Where `simf build` writes the program of `source` by default: beside it, named after
/// it with `extension` (a sketch folder's inside it, after the folder).
fn beside(source: &Path, extension: &str) -> PathBuf {
    if source.is_dir() {
        // Its name from its absolute path: `.` has none.
        let absolute = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
        let name = absolute.file_name().unwrap_or_default().to_string_lossy();
        source.join(format!("{name}.{extension}"))
    } else {
        source.with_extension(extension)
    }
}

/// Copies the program arduino-cli wrote, `file`, to `target`, byte for byte.
fn write_program(file: &Path, target: &Path) -> Result<()> {
    std::fs::copy(file, target).with_context(|| {
        format!(
            "cannot write {} (from {})",
            target.display(),
            file.display()
        )
    })?;
    println!("wrote {}", target.display());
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
    // A text parameter with no default must be given.
    let parameters: Vec<String> = component
        .parameters
        .iter()
        .map(|p| match &p.default {
            Some(default) => format!("[{}={}]", p.name, default.text),
            None => format!("{}=<text>", p.name),
        })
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
                _ if !p.choices.is_empty() => p.choices.join(", "),
                (Some(min), Some(max)) => format!("{min} to {max}"),
                (Some(min), None) => format!(">= {min}"),
                (None, Some(max)) => format!("<= {max}"),
                (None, None) => String::new(),
            };
            [
                p.name.clone(),
                p.default
                    .as_ref()
                    .map_or_else(|| "(text, required)".to_string(), |d| d.text.clone()),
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
        println!("  {place:>width$}  {}", event.what);
    }
}

/// The rms value of the noise at the output and referred to the input, over the
/// frequencies of a `.noise`.
fn print_total_noise(dataset: &Dataset) {
    let Some(axis) = &dataset.axis else {
        return;
    };
    for signal in &dataset.signals {
        let total = match signal.name.get(1..) {
            Some("(onoise)" | "(inoise)") => simf_core::total_noise(&axis.values, &signal.values),
            _ => None,
        };
        if let Some(total) = total {
            let unit = if signal.name.starts_with('I') {
                "A"
            } else {
                "V"
            };
            println!(
                "  total {}: {} rms from {} to {}",
                signal.name,
                format::engineering(total, unit),
                format::engineering(axis.values[0], "Hz"),
                format::engineering(axis.values[axis.values.len() - 1], "Hz")
            );
        }
    }
}

/// The harmonics of a signal, as a `.four` line asks for them.
fn print_fourier(table: &FourierTable) {
    let f = &table.fourier;
    println!(
        "Fourier components of {} at {}",
        table.signal,
        format::engineering(f.frequency, "Hz")
    );
    let unit = if table.signal.starts_with(['i', 'I']) {
        "A"
    } else {
        "V"
    };
    println!("  mean value: {}", format::engineering(f.dc, unit));
    let first = f.harmonics.first().map_or(0.0, |h| h.amplitude);
    println!(
        "  {:>8}  {:>14}  {:>14}  {:>12}  {:>10}",
        "harmonic", "frequency", "amplitude", "of the first", "phase"
    );
    for (k, h) in f.harmonics.iter().enumerate() {
        let n = k + 1;
        let share = if first > 0.0 {
            format!("{:.4} %", 100.0 * h.amplitude / first)
        } else {
            "-".to_string()
        };
        println!(
            "  {n:>8}  {:>14}  {:>14}  {share:>12}  {:>10}",
            format::engineering(f.frequency * n as f64, "Hz"),
            format::engineering(h.amplitude, unit),
            format!("{:.2} deg", h.phase)
        );
    }
    if let Some(distortion) = f.distortion() {
        println!("  total harmonic distortion: {:.4} %", 100.0 * distortion);
    }
}

/// A value of a signal, with its unit if it has one.
fn quantity(value: f64, kind: SignalKind) -> String {
    match kind {
        SignalKind::Ratio => format::plain(value),
        kind => format::engineering(value, kind.unit()),
    }
}

fn print_dataset(dataset: &Dataset) {
    match dataset.analysis {
        AnalysisKind::OperatingPoint | AnalysisKind::TransferFunction => {
            println!(
                "{}",
                match dataset.analysis {
                    AnalysisKind::OperatingPoint => "Operating point",
                    _ => "Transfer function",
                }
            );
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
                    quantity(signal.values[0], signal.kind)
                );
            }
        }
        _ => {
            println!(
                "{} ({} points)",
                dataset.analysis.plot_name(),
                dataset.len()
            );
            if dataset.analysis == AnalysisKind::Noise {
                print_total_noise(dataset);
            }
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
                        quantity(value.norm(), signal.kind),
                        value.arg().to_degrees()
                    )
                } else {
                    quantity(signal.values[p], signal.kind)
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
