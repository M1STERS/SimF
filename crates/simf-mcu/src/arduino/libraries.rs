//! Arduino libraries: found, installed and removed with arduino-cli, in the sketchbook
//! that builds read (the Arduino IDE's, when the IDE's copy of arduino-cli is used).
//!
//! Each command waits for a build that is going on, and a build for it: one arduino-cli
//! runs at a time in a process.

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::Value;

use super::{ArduinoCli, CompileError, Processes, RUNNING, Ran, Runner, Settings};

/// A library of Arduino's index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub author: String,
    /// What it is for, in a sentence.
    pub sentence: String,
    /// Its versions, the newest first.
    pub versions: Vec<String>,
    /// The architectures it is made for (see [`runs_on`]).
    pub architectures: Vec<String>,
}

/// A library installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    /// The newest version, if it is not the one installed.
    pub newer: Option<String>,
    /// The headers a sketch includes to use it.
    pub includes: Vec<String>,
    pub architectures: Vec<String>,
    /// Whether it is in the user's sketchbook, and not one that comes with the IDE.
    pub can_remove: bool,
}

/// A library that another needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    pub name: String,
    pub version: String,
    /// The version installed, if it is.
    pub installed: Option<String>,
}

/// A library a build used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Used {
    pub name: String,
    pub version: String,
    /// It comes with the board's core.
    pub with_board: bool,
}

/// Whether a library made for `architectures` says it runs on the board `fqbn`
/// (`arduino:avr:uno`: its architecture is `avr`).
pub fn runs_on(architectures: &[String], fqbn: &str) -> bool {
    let architecture = fqbn.split(':').nth(1).unwrap_or("");
    architectures.is_empty()
        || architectures
            .iter()
            .any(|a| a == "*" || a.eq_ignore_ascii_case(architecture))
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or("").to_string()
}

fn texts(value: &Value, key: &str) -> Vec<String> {
    list(value, key)
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// The array at `key`; arduino-cli leaves an empty one out.
fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// An author without the address after it: `Ann <ann@example.org>`.
fn without_address(author: &str) -> String {
    match author.split_once('<') {
        Some((name, _)) if !name.trim().is_empty() => name.trim().to_string(),
        _ => author.trim().to_string(),
    }
}

/// The libraries of a build's report.
pub(super) fn used(builder: &Value) -> Vec<Used> {
    list(builder, "used_libraries")
        .iter()
        .map(|l| Used {
            name: text(l, "name"),
            version: text(l, "version"),
            with_board: l["location"] == "platform",
        })
        .collect()
}

/// arduino-cli, ready for library commands.
#[derive(Debug, Clone)]
pub struct Libraries {
    cli: ArduinoCli,
    runner: Arc<dyn Runner>,
}

impl Libraries {
    /// arduino-cli as `settings` find it: the one that builds.
    pub fn new(settings: &Settings) -> Result<Self, CompileError> {
        let runner = settings.runner.clone();
        let runner = runner.unwrap_or_else(|| Arc::new(Processes));
        Ok(Self::with(settings.cli()?, runner))
    }

    /// `cli`, run by `runner`.
    pub fn with(cli: ArduinoCli, runner: Arc<dyn Runner>) -> Self {
        Self { cli, runner }
    }

    /// The libraries of the index that match `text`, as arduino-cli ranks them.
    pub fn search(&self, text: &str) -> Result<Vec<Found>, CompileError> {
        let answer = self.ask(&["lib", "search", "--omit-releases-details"], &[text])?;
        Ok(list(&answer, "libraries").iter().map(found).collect())
    }

    /// The libraries installed, by name.
    pub fn installed(&self) -> Result<Vec<Installed>, CompileError> {
        let newer = self.ask(&["lib", "list", "--updatable"], &[])?;
        let newer = list(&newer, "installed_libraries");
        let answer = self.ask(&["lib", "list"], &[])?;
        let mut installed: Vec<Installed> = list(&answer, "installed_libraries")
            .iter()
            .map(|entry| {
                let library = &entry["library"];
                let newer = newer
                    .iter()
                    .find(|n| n["library"]["install_dir"] == library["install_dir"])
                    .map(|n| text(&n["release"], "version"));
                Installed {
                    name: text(library, "name"),
                    version: text(library, "version"),
                    newer: newer.filter(|v| !v.is_empty()),
                    includes: texts(library, "provides_includes"),
                    architectures: texts(library, "architectures"),
                    can_remove: library["location"] == "user",
                }
            })
            .collect();
        installed.sort_by_key(|i| i.name.to_lowercase());
        Ok(installed)
    }

    /// The other libraries that version `version` of `name` needs.
    pub fn needs(&self, name: &str, version: &str) -> Result<Vec<Need>, CompileError> {
        let answer = self.ask(&["lib", "deps"], &[&format!("{name}@{version}")])?;
        Ok(list(&answer, "dependencies")
            .iter()
            .map(|d| Need {
                name: text(d, "name"),
                version: text(d, "version_required"),
                installed: d["version_installed"].as_str().map(str::to_string),
            })
            .filter(|need| need.name != name)
            .collect())
    }

    /// Installs version `version` of `name`, in place of another, and what it needs.
    pub fn install(&self, name: &str, version: &str) -> Result<(), CompileError> {
        self.run(&["lib", "install"], &[&format!("{name}@{version}")])
            .map(drop)
    }

    /// Removes `name`, not what it brought. One that is not there is no error.
    pub fn uninstall(&self, name: &str) -> Result<(), CompileError> {
        self.run(&["lib", "uninstall"], &[name]).map(drop)
    }

    /// Downloads the index of libraries again.
    pub fn update_index(&self) -> Result<(), CompileError> {
        self.run(&["lib", "update-index"], &[]).map(drop)
    }

    /// When the index of libraries was last downloaded, if it was.
    pub fn index_date(&self) -> Option<SystemTime> {
        let data = self.ask(&["config", "get", "directories.data"], &[]).ok()?;
        let index = Path::new(data.as_str()?).join("library_index.json");
        std::fs::metadata(index).ok()?.modified().ok()
    }

    /// Runs `command` on `about`, which is never read as an option, once no build or
    /// other command runs.
    fn run(&self, command: &[&str], about: &[&str]) -> Result<Ran, CompileError> {
        let mut args: Vec<OsString> = command.iter().map(OsString::from).collect();
        args.extend(["--format", "json"].map(OsString::from));
        if let Some(config) = &self.cli.config {
            args.push("--config-file".into());
            args.push(config.clone().into_os_string());
        }
        if !about.is_empty() {
            args.push("--".into());
            args.extend(about.iter().map(OsString::from));
        }
        let ran = {
            let _one_at_a_time = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            self.runner.run(&self.cli.program, &args)
        }
        .map_err(|e| CompileError::Run {
            program: self.cli.program.clone(),
            error: e.to_string(),
        })?;
        if ran.success {
            return Ok(ran);
        }
        // `{"error": …}`, after what it said of its progress.
        let said = String::from_utf8_lossy(&ran.stderr);
        let error = said
            .find('{')
            .and_then(|at| serde_json::from_str::<Value>(&said[at..]).ok())
            .and_then(|answer| answer["error"].as_str().map(str::to_string));
        Err(CompileError::Refused {
            said: error.unwrap_or_else(|| said.trim().to_string()),
        })
    }

    /// The answer of `command`, read as JSON.
    fn ask(&self, command: &[&str], about: &[&str]) -> Result<Value, CompileError> {
        let ran = self.run(command, about)?;
        serde_json::from_slice(&ran.stdout).map_err(|_| CompileError::Unreadable {
            program: self.cli.program.clone(),
            output: String::from_utf8_lossy(&ran.stdout).trim().to_string(),
        })
    }
}

fn found(library: &Value) -> Found {
    let latest = &library["latest"];
    let mut versions = texts(library, "available_versions");
    versions.reverse();
    Found {
        name: text(library, "name"),
        author: without_address(&text(latest, "author")),
        sentence: text(latest, "sentence"),
        versions,
        architectures: texts(latest, "architectures"),
    }
}
