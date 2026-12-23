//! How a sketch is compiled, for a program that reads C++ as its compiler does
//! (`clangd`, for completion): the flags of arduino-cli's compilation database, and the
//! compiler's own include folders, which a database leaves out.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{CompileError, Compiler, RUNNING, Report, prepare};

/// How the files of a sketch are compiled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    /// The compiler, such as `…/bin/avr-g++`.
    pub driver: PathBuf,
    /// Its arguments, as clang takes them, without a source or an output.
    pub arguments: Vec<String>,
}

impl Compiler {
    /// How `source` is compiled for `board`, without compiling it (a few seconds: it looks
    /// for the libraries the sketch includes). A mistake in the sketch does not stop it.
    pub fn flags(&self, source: &Path, board: &str) -> Result<Flags, CompileError> {
        let prepared = prepare(source, &self.cache, board)?;
        // In a folder of its own: a build goes on from what is in its folder.
        let folder = prepared.build.with_file_name("flags");
        let args = self.arguments(&prepared, board, &folder, &["--only-compilation-database"]);
        let ran = {
            let _one_at_a_time = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            self.run(&args)
        }?;
        let said = String::from_utf8_lossy(&ran.stdout);
        let unreadable = |output: &str| CompileError::Unreadable {
            program: self.cli.program.clone(),
            output: output.trim().to_string(),
        };
        let report = Report::parse(&said).ok_or_else(|| unreadable(&said))?;
        if !report.success {
            return Err(CompileError::Refused {
                said: report.error.unwrap_or(report.compiler_err),
            });
        }
        let file = folder.join("compile_commands.json");
        let bytes = fs::read(&file).map_err(|e| CompileError::io("read", &file, &e))?;
        let (driver, arguments) = serde_json::from_slice(&bytes)
            .ok()
            .and_then(|database| sketchs(&database))
            .ok_or_else(|| unreadable("a compilation database without the sketch"))?;
        let mut flags = Flags { driver, arguments };
        for folder in self.own_folders(&flags) {
            flags.arguments.extend(["-isystem".into(), folder]);
        }
        flags.arguments.splice(0..0, target(&flags.driver));
        Ok(flags)
    }

    /// The folders where the compiler of `flags` looks by itself; none if it does not say.
    fn own_folders(&self, flags: &Flags) -> Vec<String> {
        let mut args: Vec<OsString> = flags
            .arguments
            .iter()
            .filter(|a| a.starts_with("-m"))
            .map(OsString::from)
            .collect();
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        args.extend(["-x", "c++", "-E", "-v", null].map(OsString::from));
        let Ok(ran) = self.runner.run(&flags.driver, &args) else {
            return Vec::new();
        };
        String::from_utf8_lossy(&ran.stderr)
            .lines()
            .skip_while(|l| !l.starts_with("#include <...>"))
            .skip(1)
            .take_while(|l| l.starts_with(' '))
            .map(|l| l.trim().to_string())
            .collect()
    }
}

/// The compiler of the sketch itself in `database`, and the arguments clang takes too.
fn sketchs(database: &Value) -> Option<(PathBuf, Vec<String>)> {
    let entry = database.as_array()?.iter().find(|e| {
        let file = e["file"].as_str();
        file.is_some_and(|f| f.ends_with(".ino.cpp"))
    })?;
    let file = entry["file"].as_str()?;
    let mut words = entry["arguments"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str);
    let driver = PathBuf::from(words.next()?);
    let mut arguments = Vec::new();
    while let Some(word) = words.next() {
        match word {
            "-o" => drop(words.next()),
            "-c" | "-MMD" | "-flto" => {}
            _ if word == file => {}
            _ => arguments.push(word.to_string()),
        }
    }
    Some((driver, arguments))
}

/// `--target=avr` for `avr-g++`: clang compiles for this computer otherwise.
fn target(driver: &Path) -> Option<String> {
    let name = driver.file_name()?.to_str()?;
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let target = name.strip_suffix("-g++").or(name.strip_suffix("-gcc"))?;
    Some(format!("--target={target}"))
}
