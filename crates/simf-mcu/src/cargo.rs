//! Firmware from a Rust project: cargo, found on the user's machine, builds it as
//! `cargo build --release` does in the project's folder.
//!
//! - **Finding cargo** ([`find`]): the path given (`--cargo`), then the variable
//!   `SIMF_CARGO`, then the folders of `PATH`, then `bin` in cargo's home (`CARGO_HOME`,
//!   else `.cargo` in the user's home), then SimF's own copy ([`own_folder`]). A path given
//!   that does not exist is an error; so is finding nothing, with where to get Rust. The variable `CARGO` is not read: a cargo
//!   running SimF sets it to its toolchain's own cargo, which would not read the
//!   project's `rust-toolchain.toml`.
//! - **SimF's own copy** is the user's to ask for (Help › Set up Rust for the ESP32-C3…). It
//!   is Rust's `gnullvm` version, which needs none of Microsoft's tools, with rustup's and
//!   cargo's folders of its own ([`environment`]). It also builds what another cargo could
//!   not for want of a linker or of the project's target.
//! - **Building** ([`Builder`]): `cargo build --release
//!   --message-format=json-render-diagnostics`, run in the project's folder (rustup
//!   chooses the toolchain by the folder), without the variables by which a cargo running
//!   SimF would choose the toolchain or the build's flags ([`UNSET`]). The programs are
//!   the bin targets of cargo's artifact messages, with their files ([`Program`]).
//!   Cargo's rendered errors are shown as they are; a missing Rust target is named, with
//!   the command that adds it ([`BuildError`]).

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::arduino::{Processes, Runner};
use crate::progress::{self, Progress};

/// cargo's program file.
pub const PROGRAM: &str = if cfg!(windows) { "cargo.exe" } else { "cargo" };

/// The variable that names cargo.
const VARIABLE: &str = "SIMF_CARGO";

/// The variables a build is run without: set by a cargo or rustup running SimF (`cargo
/// +1.88 test` sets `RUSTUP_TOOLCHAIN`), they would choose the firmware's toolchain,
/// compiler, flags, target or folder.
pub const UNSET: &[&str] = &[
    "RUSTUP_TOOLCHAIN",
    "RUSTC",
    "RUSTC_WRAPPER",
    "RUSTC_WORKSPACE_WRAPPER",
    "RUSTFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_BUILD_RUSTFLAGS",
    "CARGO_BUILD_TARGET",
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_TARGET_DIR",
];

/// The kind of Rust of SimF's own copy: it links with the linker it brings.
pub const OWN_HOST: &str = "x86_64-pc-windows-gnullvm";

/// The folder of SimF's own copy of Rust, which may not be there: rustup's folder and
/// cargo's are in it. None on a system for which SimF gets none.
pub fn own_folder(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    crate::host::own_folder("rust", var)
}

/// The cargo of a copy of Rust in `folder`.
pub fn own_program(folder: &Path) -> PathBuf {
    folder.join("cargo").join("bin").join(PROGRAM)
}

/// The variables the programs of a copy of Rust in `folder` run with: its own folders, and
/// the linker that comes with it.
pub fn own_variables(folder: &Path) -> Vec<(&'static str, OsString)> {
    vec![
        ("RUSTUP_HOME", folder.join("rustup").into()),
        ("CARGO_HOME", folder.join("cargo").into()),
        (
            "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER",
            "rust-lld".into(),
        ),
    ]
}

/// The variables `program` (cargo, rustup or what they start) needs: [`own_variables`] if
/// it is in a folder like that of SimF's own copy, else none.
pub fn environment(program: &Path) -> Vec<(&'static str, OsString)> {
    let folder = program
        .ancestors()
        .skip(1)
        .find(|f| own_program(f).is_file() && f.join("rustup").is_dir());
    folder.map(own_variables).unwrap_or_default()
}

/// Finds cargo: `given` (`--cargo`), then `SIMF_CARGO`, `PATH`, cargo's home and SimF's own
/// copy, read through `var`.
pub fn find(
    given: Option<PathBuf>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, BuildError> {
    Lookup::from_variables(given, var).find()
}

/// Where SimF looks for cargo, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lookup {
    /// The path given (`--cargo`).
    pub given: Option<PathBuf>,
    /// The variable `SIMF_CARGO`.
    pub variable: Option<PathBuf>,
    /// The folders of `PATH`, then `bin` in cargo's home.
    pub folders: Vec<PathBuf>,
    /// The folder of SimF's own copy.
    pub own: Option<PathBuf>,
}

impl Lookup {
    /// Where to look, from the environment's variables as `var` gives them, with `given`
    /// first.
    pub fn from_variables(given: Option<PathBuf>, var: impl Fn(&str) -> Option<OsString>) -> Self {
        let path = var("PATH").unwrap_or_default();
        let home = var("CARGO_HOME").map(PathBuf::from).or_else(|| {
            let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            var(user).map(|h| PathBuf::from(h).join(".cargo"))
        });
        let folders = std::env::split_paths(&path);
        Self {
            given,
            variable: var(VARIABLE).map(PathBuf::from),
            folders: folders.chain(home.map(|h| h.join("bin"))).collect(),
            own: own_folder(&var),
        }
    }

    /// cargo: the first place that has it.
    pub fn find(&self) -> Result<PathBuf, BuildError> {
        for (by, path) in [("--cargo", &self.given), (VARIABLE, &self.variable)] {
            if let Some(path) = path {
                if path.is_file() {
                    return Ok(path.clone());
                }
                let path = path.clone();
                return Err(BuildError::Missing { by, path });
            }
        }
        let mut all = self.folders.iter().map(|f| f.join(PROGRAM));
        all.find(|p| p.is_file())
            .or_else(|| self.own_cargo())
            .ok_or(BuildError::NotFound)
    }

    /// SimF's own cargo, if it is there.
    pub fn own_cargo(&self) -> Option<PathBuf> {
        let own = self.own.as_deref().map(own_program);
        own.filter(|p| p.is_file())
    }
}

/// How cargo is found and run: the settings of a netlist's reading.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// cargo's path, given (`--cargo`).
    pub cargo: Option<PathBuf>,
    /// Where to look for cargo; None: by the process's variables. `cargo` comes first in
    /// either.
    pub lookup: Option<Lookup>,
    /// How to run it; None: [`Processes`].
    pub runner: Option<Arc<dyn Runner>>,
    /// Where a build tells how far it is.
    pub progress: Progress,
}

impl Settings {
    /// Where these settings look for cargo.
    pub fn lookup(&self) -> Lookup {
        let given = self.cargo.clone();
        match &self.lookup {
            Some(lookup) => Lookup {
                given: given.or_else(|| lookup.given.clone()),
                ..lookup.clone()
            },
            None => Lookup::from_variables(given, |name| std::env::var_os(name)),
        }
    }

    /// The cargo these settings give.
    pub fn find(&self) -> Result<PathBuf, BuildError> {
        self.lookup().find()
    }

    /// The builder these settings give.
    pub fn builder(&self) -> Result<Builder, BuildError> {
        let lookup = self.lookup();
        let program = lookup.find()?;
        let runner = self.runner.clone().unwrap_or_else(|| Arc::new(Processes));
        // (One that was given is the one that builds.)
        let given = lookup.given.is_some() || lookup.variable.is_some();
        let own = lookup.own_cargo().filter(|own| !given && *own != program);
        Ok(Builder {
            own,
            progress: self.progress.clone(),
            ..Builder::with(program, runner)
        })
    }
}

/// A program cargo built: its bin target's name and its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub elf: PathBuf,
}

/// Builds Rust projects with a cargo.
#[derive(Debug, Clone)]
pub struct Builder {
    program: PathBuf,
    /// SimF's own, for what `program` lacks the tools to build.
    own: Option<PathBuf>,
    runner: Arc<dyn Runner>,
    progress: Progress,
}

impl Builder {
    /// The cargo at `program`, run as a process.
    pub fn new(program: PathBuf) -> Self {
        Builder::with(program, Arc::new(Processes))
    }

    /// The cargo at `program`, run by `runner` (a stand-in in tests).
    pub fn with(program: PathBuf, runner: Arc<dyn Runner>) -> Self {
        Builder {
            program,
            own: None,
            runner,
            progress: Progress::default(),
        }
    }

    /// Builds the project in `folder` and gives its programs, in cargo's order.
    pub fn build(&self, folder: &Path) -> Result<Vec<Program>, BuildError> {
        match (self.build_with(&self.program, folder), &self.own) {
            (Err(BuildError::MissingTarget { .. } | BuildError::MissingLinker), Some(own)) => {
                self.build_with(own, folder)
            }
            (built, _) => built,
        }
    }

    fn build_with(&self, cargo: &Path, folder: &Path) -> Result<Vec<Program>, BuildError> {
        if !folder.join("Cargo.toml").is_file() {
            return Err(BuildError::NotProject {
                folder: folder.to_path_buf(),
            });
        }
        let args: Vec<OsString> = [
            "build",
            // SimF reads the errors: no colours in them, whatever cargo is set to.
            "--color",
            "never",
            "--release",
            "--message-format=json-render-diagnostics",
        ]
        .map(OsString::from)
        .to_vec();
        let building = self.progress.begin(folder);
        let mut told = |said: &str| {
            if let Some(fraction) = progress::counted(said) {
                building.done(fraction);
            }
        };
        let ran = self
            .runner
            .run_in_told(folder, UNSET, cargo, &args, &progress::COUNTED, &mut told)
            .map_err(|e| BuildError::Run {
                program: cargo.to_path_buf(),
                error: e.to_string(),
            })?;
        if !ran.success {
            let stderr = progress::without_bars(&String::from_utf8_lossy(&ran.stderr));
            if let Some(target) = missing_target(&stderr) {
                return Err(BuildError::MissingTarget { target });
            }
            if stderr.contains(NO_LINKER) {
                return Err(BuildError::MissingLinker);
            }
            return Err(BuildError::Failed {
                project: folder.to_path_buf(),
                details: stderr.trim_end().to_string(),
            });
        }
        let programs: Vec<Program> = String::from_utf8_lossy(&ran.stdout)
            .lines()
            .filter_map(|line| program(&serde_json::from_str(line).ok()?))
            .collect();
        if programs.is_empty() {
            return Err(BuildError::NoProgram {
                project: folder.to_path_buf(),
            });
        }
        Ok(programs)
    }
}

/// The program of a `compiler-artifact` message of a bin target.
fn program(message: &Value) -> Option<Program> {
    if message["reason"] != "compiler-artifact" {
        return None;
    }
    let kinds = message["target"]["kind"].as_array()?;
    if !kinds.iter().any(|k| k == "bin") {
        return None;
    }
    Some(Program {
        name: message["target"]["name"].as_str()?.to_string(),
        elf: PathBuf::from(message["executable"].as_str()?),
    })
}

/// The target rustc says "may not be installed" (`` the `<target>` target may not be
/// installed ``).
fn missing_target(stderr: &str) -> Option<String> {
    stderr.lines().find_map(|line| {
        let before = line.split_once("` target may not be installed")?.0;
        Some(before.rsplit_once('`')?.1.to_string())
    })
}

/// What rustc says without Microsoft's linker, which Rust's usual version for Windows needs.
const NO_LINKER: &str = "linker `link.exe` not found";

/// Whether an error of a build is that Rust, or a part of it that a program for the ESP32-C3
/// needs, is missing: what [`own_folder`]'s copy has.
pub fn missing(message: &str) -> bool {
    [NOT_FOUND, NO_TARGET, NO_TOOLS]
        .iter()
        .any(|m| message.contains(m))
}

/// How the errors that [`missing`] knows begin.
const NOT_FOUND: &str = "cargo was not found";
const NO_TARGET: &str = "the Rust target `";
const NO_TOOLS: &str = "the installed Rust needs Microsoft's C++ build tools";

/// Why cargo found or built nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// A path given for cargo does not exist.
    Missing {
        /// What gave it: `--cargo` or the variable.
        by: &'static str,
        path: PathBuf,
    },
    /// cargo is nowhere SimF looks.
    NotFound,
    /// A folder without a `Cargo.toml`.
    NotProject { folder: PathBuf },
    /// cargo could not be run.
    Run { program: PathBuf, error: String },
    /// The project's Rust target is not installed.
    MissingTarget { target: String },
    /// Rust's usual version for Windows is installed without Microsoft's linker.
    MissingLinker,
    /// The build failed.
    Failed {
        project: PathBuf,
        /// Cargo's rendered errors.
        details: String,
    },
    /// cargo refused a command on the project's crates, in its own words.
    Refused { said: String },
    /// The project has no program.
    NoProgram { project: PathBuf },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::Missing { by, path } => {
                let by = if *by == VARIABLE {
                    format!("{VARIABLE} names")
                } else {
                    format!("given by {by}")
                };
                write!(f, "the cargo {by} (`{}`) does not exist", path.display())
            }
            BuildError::NotFound => write!(
                f,
                "{NOT_FOUND} (SimF looked at {VARIABLE}, in PATH and in cargo's \
                 home): install Rust from https://rustup.rs"
            ),
            BuildError::NotProject { folder } => write!(
                f,
                "`{}` is not a Cargo project: it has no Cargo.toml",
                folder.display()
            ),
            BuildError::Run { program, error } => {
                write!(
                    f,
                    "cargo (`{}`) could not be run: {error}",
                    program.display()
                )
            }
            BuildError::MissingTarget { target } => write!(
                f,
                "{NO_TARGET}{target}` is not installed: run `rustup target add {target}`"
            ),
            BuildError::MissingLinker => write!(
                f,
                "{NO_TOOLS} (`link.exe`), which are not there: install them \
                 (https://rust-lang.github.io/rustup/installation/windows-msvc.html)"
            ),
            BuildError::Failed { project, details } => {
                write!(
                    f,
                    "cargo could not build `{}`:\n{details}",
                    project.display()
                )
            }
            BuildError::Refused { said } => f.write_str(said),
            BuildError::NoProgram { project } => write!(
                f,
                "cargo built `{}`, but it has no program (no bin target)",
                project.display()
            ),
        }
    }
}

impl std::error::Error for BuildError {}
