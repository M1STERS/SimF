//! Crates for a Cargo project: found, added and removed with cargo, in the project's
//! folder, so that rustup, the project's configuration and its registries are those of
//! its builds.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::arduino::{Processes, Ran, Runner};
use crate::cargo::{self, BuildError, Settings, UNSET};

/// A crate a search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoundCrate {
    pub name: String,
    /// Its newest version.
    pub version: String,
    /// What it is; cargo cuts a long one short.
    pub about: String,
}

/// A feature of a crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    pub name: String,
    /// Whether the crate's `default` feature turns it on.
    pub by_default: bool,
}

/// What a version of a crate is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub about: String,
    /// Whether it has a `default` feature, which `--no-default-features` turns off.
    pub has_default: bool,
    /// Its other features, but for those named as private (`__…`).
    pub features: Vec<Feature>,
}

/// A crate to add, or to change to this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Add {
    pub name: String,
    pub version: String,
    pub default_features: bool,
    pub features: Vec<String>,
}

/// cargo, ready for the crates of a project.
#[derive(Debug, Clone)]
pub struct Crates {
    program: PathBuf,
    folder: PathBuf,
    runner: Arc<dyn Runner>,
}

impl Crates {
    /// The cargo that `settings` find, for the project in `folder`.
    pub fn new(settings: &Settings, folder: &Path) -> Result<Self, BuildError> {
        let program = cargo::find(settings.cargo.clone(), |name| std::env::var_os(name))?;
        let runner = settings.runner.clone();
        let runner = runner.unwrap_or_else(|| Arc::new(Processes));
        Ok(Self::with(program, folder.to_path_buf(), runner))
    }

    /// The cargo at `program`, run by `runner`, for the project in `folder`.
    pub fn with(program: PathBuf, folder: PathBuf, runner: Arc<dyn Runner>) -> Self {
        Self {
            program,
            folder,
            runner,
        }
    }

    /// The crates that match `text`, as the registry ranks them, fifty at most.
    pub fn search(&self, text: &str) -> Result<Vec<FoundCrate>, BuildError> {
        let ran = self.run("search", &["--limit", "50"], text)?;
        Ok(String::from_utf8_lossy(&ran.stdout)
            .lines()
            .filter_map(found)
            .collect())
    }

    /// What version `version` of `name` is.
    pub fn info(&self, name: &str, version: &str) -> Result<Info, BuildError> {
        // Without `--verbose` it only counts the features of a crate that has many.
        let ran = self.run("info", &["--verbose"], &format!("{name}@{version}"))?;
        Ok(info(&String::from_utf8_lossy(&ran.stdout)))
    }

    /// Adds a dependency to the project, or changes the one of that name: cargo keeps
    /// the features it had.
    pub fn add(&self, add: &Add) -> Result<(), BuildError> {
        let mut options = Vec::new();
        if !add.default_features {
            options.push("--no-default-features");
        }
        let features = add.features.join(",");
        if !features.is_empty() {
            options.extend(["--features", &features]);
        }
        let which = format!("{}@{}", add.name, add.version);
        self.run("add", &options, &which).map(drop)
    }

    /// Removes the dependency `name` from the project.
    pub fn remove(&self, name: &str) -> Result<(), BuildError> {
        self.run("remove", &[], name).map(drop)
    }

    /// Runs `command` on `about`, which is never read as an option.
    fn run(&self, command: &str, options: &[&str], about: &str) -> Result<Ran, BuildError> {
        let mut args = vec![command, "--color", "never"];
        args.extend(options);
        args.extend(["--", about]);
        let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
        let ran = self
            .runner
            .run_in(&self.folder, UNSET, &self.program, &args)
            .map_err(|e| BuildError::Run {
                program: self.program.clone(),
                error: e.to_string(),
            })?;
        if ran.success {
            return Ok(ran);
        }
        // From `error: ` on: its progress comes before.
        let said = String::from_utf8_lossy(&ran.stderr).replace("\r\n", "\n");
        let error = match said.strip_prefix("error: ") {
            Some(error) => error,
            None => said.split_once("\nerror: ").map_or(&*said, |(_, e)| e),
        };
        Err(BuildError::Refused {
            said: error.trim().to_string(),
        })
    }
}

/// A line of a search: `heapless = "0.9.4"    # what it is`.
fn found(line: &str) -> Option<FoundCrate> {
    let (name, rest) = line.split_once(" = \"")?;
    let (version, rest) = rest.split_once('"')?;
    let about = rest.trim_start().strip_prefix('#').unwrap_or("");
    Some(FoundCrate {
        name: name.to_string(),
        version: version.to_string(),
        about: about.trim().to_string(),
    })
}

/// What `cargo info` says: its name and keywords, its description, `key: value` lines
/// from `version:` on, then its features.
fn info(said: &str) -> Info {
    let mut lines = said.lines().skip(1);
    let about: Vec<&str> = lines
        .by_ref()
        .take_while(|l| !l.starts_with("version: "))
        .map(str::trim)
        .collect();
    let mut info = Info {
        about: about.join(" ").trim().to_string(),
        ..Info::default()
    };
    let features = lines.skip_while(|l| *l != "features:").skip(1);
    for line in features.take_while(|l| l.starts_with(' ')) {
        let Some((name, _)) = line.split_once(" = ") else {
            continue;
        };
        let name = name.trim();
        let (name, by_default) = match name.strip_prefix('+') {
            Some(name) => (name, true),
            None => (name, false),
        };
        if name == "default" {
            info.has_default = true;
        } else if !name.starts_with("__") {
            info.features.push(Feature {
                name: name.to_string(),
                by_default,
            });
        }
    }
    info
}
