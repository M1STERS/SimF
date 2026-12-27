//! `simf models`: the models of component vendors, which SimF does not ship.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use simf_models::{Added, KNOWN, ModelFile, Problem};

#[derive(Debug, Args)]
pub(crate) struct ModelsArgs {
    #[command(subcommand)]
    command: Option<ModelsCommand>,
}

#[derive(Debug, Subcommand)]
enum ModelsCommand {
    /// Add a file you downloaded, a model or the ZIP file it came in, to your models folder.
    Add(AddArgs),
}

#[derive(Debug, Args)]
struct AddArgs {
    /// The downloaded file.
    file: PathBuf,
    /// The subcircuit to make a component of, when the file has several and is not a model
    /// SimF knows.
    #[arg(long, value_name = "NAME")]
    subcircuit: Option<String>,
    /// The name of the new component; by default the subcircuit's.
    #[arg(long, value_name = "NAME")]
    name: Option<String>,
    /// Add it even if it is another version of a model than the one SimF was tested with.
    #[arg(long)]
    other_version: bool,
    /// Replace files of the same name with other contents in the models folder.
    #[arg(long)]
    replace: bool,
}

pub(crate) fn run(args: &ModelsArgs) -> Result<()> {
    let folder = simf_models::models_folder()
        .context("there is no folder for your models: set SIMF_MODELS_DIR to one")?;
    match &args.command {
        None => {
            list(&folder);
            Ok(())
        }
        Some(ModelsCommand::Add(args)) => add(args, &folder),
    }
}

fn list(folder: &Path) {
    println!(
        "SimF does not ship the models of component vendors. These of its components need one:"
    );
    for known in KNOWN {
        let path = folder.join(known.file);
        println!();
        println!("{}: {}", known.component, known.file);
        println!("  vendor: {}", known.terms.vendor);
        if path.is_file() {
            println!("  added:  {}", path.display());
            continue;
        }
        println!("  get it: {}", known.link);
        println!("          {}", known.download);
        println!(
            "  terms:  {}\n          As read on {}: {}",
            known.terms.url, known.terms.read, known.terms.summary
        );
    }
    println!();
    println!("Download the file in your browser, then: simf models add FILE");
    println!("Your models folder: {}", folder.display());
}

fn add(args: &AddArgs, folder: &Path) -> Result<()> {
    let file = args.file.display();
    let models =
        simf_models::open(&args.file, folder).map_err(|e| anyhow::anyhow!("{file}: {e}"))?;
    let added = match models.first().and_then(|m| Some((m, m.known()?))) {
        // Under its own name, or made into another component, it is the file that SimF's own
        // component uses.
        Some((model, known)) => {
            if model.is_tested() {
                println!("{}: this is the version SimF was tested with", known.file);
            } else if args.other_version {
                println!("{}: another version than SimF was tested with", known.file);
            } else {
                bail!(
                    "{file}: `{}` is another version than the one SimF was tested with. Vendors do update their files: if you trust it, add `--other-version`",
                    known.file
                );
            }
            if args.subcircuit.is_none() && args.name.is_none() {
                simf_models::add_known(model, known, folder, args.replace)
            } else {
                add_chosen(args, std::slice::from_ref(model), folder)?
            }
        }
        None => add_chosen(args, &models, folder)?,
    };
    let Added { component, written } = added.map_err(|e| match e {
        Problem::Exists(_) => anyhow::anyhow!("{file}: {e}: `--replace` replaces it"),
        e => anyhow::anyhow!("{file}: {e}"),
    })?;
    if written.is_empty() {
        println!("It was already added.");
    }
    for path in written {
        println!("wrote {}", path.display());
    }
    println!("Use it as `{component}`: `simf components {component}` shows its pins.");
    Ok(())
}

/// Makes a component of the subcircuit of `models` that `args` choose.
fn add_chosen(
    args: &AddArgs,
    models: &[ModelFile],
    folder: &Path,
) -> Result<Result<Added, Problem>> {
    let (model, subcircuit) = choose(models, args.subcircuit.as_deref())
        .with_context(|| args.file.display().to_string())?;
    let name = match &args.name {
        Some(name) => name.clone(),
        None => simf_models::suggest_name(&model.name, subcircuit, folder),
    };
    Ok(simf_models::add(
        model,
        &subcircuit.name,
        &name,
        folder,
        args.replace,
    ))
}

/// The subcircuit `wanted` of the `models`, or the only one there is.
fn choose<'a>(
    models: &'a [ModelFile],
    wanted: Option<&str>,
) -> Result<(&'a ModelFile, &'a simf_models::Subcircuit)> {
    let mut found = Vec::new();
    let mut unread = Vec::new();
    for model in models {
        match &model.subcircuits {
            Ok(subcircuits) => found.extend(subcircuits.iter().map(|s| (model, s))),
            Err(why) => unread.push(format!("`{}`: {why}", model.name)),
        }
    }
    if found.is_empty() {
        bail!("{}", unread.join("; "));
    }
    let matching: Vec<_> = found
        .iter()
        .filter(|(_, s)| wanted.is_none_or(|w| s.name.eq_ignore_ascii_case(w)))
        .collect();
    match matching[..] {
        [one] => Ok(*one),
        _ => {
            let list: Vec<String> = found
                .iter()
                .map(|(m, s)| format!("\n  {} ({}) in `{}`", s.name, s.nodes.join(" "), m.name))
                .collect();
            let what = match (wanted, matching.is_empty()) {
                (Some(w), true) => format!("there is no subcircuit `{w}` in it"),
                (Some(w), false) => format!("it has several subcircuits `{w}`"),
                (None, _) => "it has several subcircuits: choose one with `--subcircuit`".into(),
            };
            bail!("{what}. It has:{}", list.concat());
        }
    }
}
