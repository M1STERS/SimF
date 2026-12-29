//! Firmware from a Rust project: cargo, found on the user's machine, builds it as
//! `cargo build --release` does in the project's folder.
//!
//! - **Finding cargo** ([`find`]): the path given (`--cargo`), then the variable
//!   `SIMF_CARGO`, then the folders of `PATH`, then `bin` in cargo's home (`CARGO_HOME`,
//!   else `.cargo` in the user's home). A path given that does not exist is an error; so is
//!   finding nothing, with where to get Rust. The variable `CARGO` is not read: a cargo
//!   running SimF sets it to its toolchain's own cargo, which would not read the
//!   project's `rust-toolchain.toml`.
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

/// Finds cargo: `given` (`--cargo`), then `SIMF_CARGO`, `PATH` and cargo's home, read
/// through `var`.
pub fn find(
    given: Option<PathBuf>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, BuildError> {
    for (by, path) in [
        ("--cargo", given),
        (VARIABLE, var(VARIABLE).map(PathBuf::from)),
    ] {
        if let Some(path) = path {
            if path.is_file() {
                return Ok(path);
            }
            return Err(BuildError::Missing { by, path });
        }
    }
    let path = var("PATH").unwrap_or_default();
    for folder in std::env::split_paths(&path) {
        let candidate = folder.join(PROGRAM);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let home = var("CARGO_HOME").map(PathBuf::from).or_else(|| {
        let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        var(user).map(|h| PathBuf::from(h).join(".cargo"))
    });
    if let Some(home) = home {
        let candidate = home.join("bin").join(PROGRAM);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(BuildError::NotFound)
}

/// How cargo is found and run: the settings of a netlist's reading.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// cargo's path, given (`--cargo`).
    pub cargo: Option<PathBuf>,
    /// How to run it; None: [`Processes`].
    pub runner: Option<Arc<dyn Runner>>,
}

impl Settings {
    /// The builder these settings give: cargo found as [`find`] says, from the process's
    /// variables.
    pub fn builder(&self) -> Result<Builder, BuildError> {
        let program = find(self.cargo.clone(), |name| std::env::var_os(name))?;
        let runner = self.runner.clone().unwrap_or_else(|| Arc::new(Processes));
        Ok(Builder::with(program, runner))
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
    runner: Arc<dyn Runner>,
}

impl Builder {
    /// The cargo at `program`, run as a process.
    pub fn new(program: PathBuf) -> Self {
        Builder::with(program, Arc::new(Processes))
    }

    /// The cargo at `program`, run by `runner` (a stand-in in tests).
    pub fn with(program: PathBuf, runner: Arc<dyn Runner>) -> Self {
        Builder { program, runner }
    }

    /// Builds the project in `folder` and gives its programs, in cargo's order.
    pub fn build(&self, folder: &Path) -> Result<Vec<Program>, BuildError> {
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
        let ran = self
            .runner
            .run_in(folder, UNSET, &self.program, &args)
            .map_err(|e| BuildError::Run {
                program: self.program.clone(),
                error: e.to_string(),
            })?;
        if !ran.success {
            let stderr = String::from_utf8_lossy(&ran.stderr);
            if let Some(target) = missing_target(&stderr) {
                return Err(BuildError::MissingTarget { target });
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
                "cargo was not found (SimF looked at {VARIABLE}, in PATH and in cargo's \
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
                "the Rust target `{target}` is not installed: run `rustup target add \
                 {target}`"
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
