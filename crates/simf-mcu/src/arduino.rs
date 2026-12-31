//! Firmware from source code: arduino-cli, found on the user's machine, compiles it as
//! the Arduino IDE does, into a build folder of SimF's cache.
//!
//! - **Finding arduino-cli** ([`Lookup`]): the path given (`--arduino-cli`), then the
//!   variable `SIMF_ARDUINO_CLI`, then the folders of `PATH`, then the copy inside the
//!   Arduino IDE 2, then SimF's own, which its window downloads if the user says yes
//!   ([`Platforms`] installs the boards' platforms with it). A path given that does not exist is an error; so is finding nothing,
//!   with how to install it.
//! - **What it compiles** ([`prepare`]): a sketch folder (`blink/blink.ino` with its
//!   tabs), or a lone file (any other `.ino`, a `.cpp` or a `.c`) in a sketch folder of
//!   its own that SimF writes in its cache: a copy of the file, rewritten only when the
//!   file changes so that arduino-cli's incremental build holds, beside an empty `.ino`
//!   for a `.cpp` or `.c`. The file's own folder is on the include path, so the headers
//!   beside it are found, and the compiler's errors are given at the file, not at its
//!   copy. A file with its own `main()` needs nothing more: the core's `main` is in its
//!   library, so the file's wins at link time, as in the IDE.
//! - **Compiling** ([`Compiler`]): `arduino-cli compile --fqbn <board> --build-path
//!   <cache folder> --format json <sketch>`, whose output gives the `.hex` it wrote, the
//!   board's MCU and F_CPU, the versions of the core and of the compiler, the program's
//!   size, and each compiler error with its file and line ([`Build`], [`CompileError`]).

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::host::background;
use crate::progress::{Building, Progress, Watched};
use serde_json::Value;

mod flags;
mod libraries;
mod setup;

pub use flags::Flags;
pub use libraries::{Found, Installed, Libraries, Need, Used, runs_on};
pub use setup::{Missing, Platforms, missing, platform_of};

/// arduino-cli's program file.
pub const PROGRAM: &str = if cfg!(windows) {
    "arduino-cli.exe"
} else {
    "arduino-cli"
};

/// How the error begins when arduino-cli is nowhere.
const NOT_FOUND: &str = "arduino-cli was not found";

/// The variable that names arduino-cli.
const VARIABLE: &str = "SIMF_ARDUINO_CLI";

/// Held while arduino-cli compiles, or finds, installs or removes a library: one at a time
/// in a process. arduino-cli 1.5.1 on Windows fails now and then when compiles run at once
/// (at its prototype step, ctags, with "exit status 1" and no message), whatever their
/// folders; and a library must not change under a compile that reads it.
static RUNNING: Mutex<()> = Mutex::new(());

/// How often a compile's build folder is looked at, for its progress.
const LOOKS: Duration = Duration::from_millis(250);

/// The variable that names SimF's cache folder.
const CACHE_VARIABLE: &str = "SIMF_CACHE_DIR";

/// Where Arduino IDE 2 keeps its copy of arduino-cli, inside its install folder.
const IDE_RESOURCES: [&str; 6] = [
    "Arduino IDE",
    "resources",
    "app",
    "lib",
    "backend",
    "resources",
];

/// Where arduino-cli was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The path given (`--arduino-cli`).
    Given,
    /// The variable `SIMF_ARDUINO_CLI`.
    Variable,
    /// A folder of `PATH`.
    Path,
    /// Inside the Arduino IDE 2.
    Ide,
    /// SimF's own copy, which it downloaded for the user (see `setup.rs`).
    Own,
}

/// arduino-cli, found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArduinoCli {
    /// Its program file.
    pub program: PathBuf,
    /// Where it was found.
    pub origin: Origin,
    /// The settings it reads (`--config-file`): the IDE's, for the IDE's copy, so that
    /// it finds the IDE's sketchbook and libraries. None: its own defaults.
    pub config: Option<PathBuf>,
}

/// Where SimF looks for arduino-cli, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lookup {
    /// The path given (`--arduino-cli`).
    pub given: Option<PathBuf>,
    /// The variable `SIMF_ARDUINO_CLI`.
    pub variable: Option<PathBuf>,
    /// The folders of `PATH`.
    pub path: Vec<PathBuf>,
    /// The Arduino IDE 2's copies: per user and for all users on Windows, in
    /// `/Applications` on macOS. (On Linux the IDE has no fixed place.)
    pub ide: Vec<PathBuf>,
    /// The IDE's settings, which its copy reads if they exist.
    pub ide_config: Option<PathBuf>,
    /// SimF's own copy: the last, so that one that the user has goes before it.
    pub own: Option<PathBuf>,
}

impl Lookup {
    /// Where to look on this machine, with `given` first.
    pub fn system(given: Option<PathBuf>) -> Self {
        Self::from_variables(given, |name| std::env::var_os(name))
    }

    /// Where to look, from the environment's variables as `var` gives them, with
    /// `given` first. An empty variable is none.
    pub fn from_variables(given: Option<PathBuf>, var: impl Fn(&str) -> Option<OsString>) -> Self {
        let set = |name: &str| var(name).filter(|v| !v.is_empty());
        let path = set("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        let bundled = |root: PathBuf| {
            IDE_RESOURCES
                .iter()
                .fold(root, |p, part| p.join(part))
                .join(PROGRAM)
        };
        let ide = if cfg!(windows) {
            [
                set("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs")),
                set("ProgramFiles").map(PathBuf::from),
            ]
            .into_iter()
            .flatten()
            .map(bundled)
            .collect()
        } else if cfg!(target_os = "macos") {
            vec![
                PathBuf::from(
                    "/Applications/Arduino IDE.app/Contents/Resources/app/lib/backend/resources",
                )
                .join(PROGRAM),
            ]
        } else {
            Vec::new()
        };
        let home = if cfg!(windows) {
            set("USERPROFILE")
        } else {
            set("HOME")
        };
        Self {
            given,
            variable: set(VARIABLE).map(PathBuf::from),
            path,
            ide,
            ide_config: home.map(|h| {
                PathBuf::from(h)
                    .join(".arduinoIDE")
                    .join("arduino-cli.yaml")
            }),
            own: setup::own_program(&var),
        }
    }

    /// arduino-cli: the first place that has it.
    pub fn find(&self) -> Result<ArduinoCli, CompileError> {
        let found = |program: &Path, origin| ArduinoCli {
            program: program.to_path_buf(),
            origin,
            config: None,
        };
        for (path, origin, by) in [
            (&self.given, Origin::Given, "`--arduino-cli`"),
            (&self.variable, Origin::Variable, VARIABLE),
        ] {
            if let Some(path) = path {
                if path.is_file() {
                    return Ok(found(path, origin));
                }
                // On Windows a program is named without its `.exe` too.
                let exe = path.with_extension("exe");
                if cfg!(windows) && path.extension().is_none() && exe.is_file() {
                    return Ok(found(&exe, origin));
                }
                return Err(CompileError::Missing {
                    by,
                    path: path.clone(),
                });
            }
        }
        if let Some(program) = self
            .path
            .iter()
            .map(|dir| dir.join(PROGRAM))
            .find(|p| p.is_file())
        {
            return Ok(found(&program, Origin::Path));
        }
        if let Some(program) = self.ide.iter().find(|p| p.is_file()) {
            return Ok(ArduinoCli {
                config: self.ide_config.clone().filter(|c| c.is_file()),
                ..found(program, Origin::Ide)
            });
        }
        if let Some(program) = self.own.as_ref().filter(|p| p.is_file()) {
            return Ok(found(program, Origin::Own));
        }
        Err(CompileError::NotFound {
            looked: self.ide.clone(),
        })
    }
}

/// SimF's cache folder, from the environment's variables as `var` gives them:
/// `SIMF_CACHE_DIR`, else a portable SimF's own, else the system's (`%LOCALAPPDATA%\SimF\cache` on Windows,
/// `~/Library/Caches/SimF` on macOS, `$XDG_CACHE_HOME/simf` or `~/.cache/simf`
/// elsewhere). None if the variables give none.
pub fn cache_folder(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = set(CACHE_VARIABLE) {
        return Some(dir);
    }
    if let Some(folder) = crate::host::portable_folder() {
        return Some(folder.join("cache"));
    }
    if cfg!(windows) {
        set("LOCALAPPDATA").map(|d| d.join("SimF").join("cache"))
    } else if cfg!(target_os = "macos") {
        set("HOME").map(|h| h.join("Library").join("Caches").join("SimF"))
    } else {
        set("XDG_CACHE_HOME")
            .map(|d| d.join("simf"))
            .or_else(|| set("HOME").map(|h| h.join(".cache").join("simf")))
    }
}

/// Whether `path` names source code that arduino-cli compiles: a folder (a sketch), or
/// a `.ino`, `.cpp` or `.c` file, in any case.
pub fn is_source(path: &Path) -> bool {
    path.is_dir()
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["ino", "cpp", "c"].contains(&e.to_ascii_lowercase().as_str()))
}

/// Checks that the folder `folder` is a sketch: that it has its main file,
/// `<folder>/<folder>.ino`.
pub fn check_folder(folder: &Path) -> Result<(), CompileError> {
    let absolute = std::path::absolute(folder).map_err(|e| CompileError::io("find", folder, &e))?;
    let name = absolute
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let main = format!("{name}.ino");
    if absolute.join(&main).is_file() {
        Ok(())
    } else {
        Err(CompileError::NotSketch {
            folder: folder.to_path_buf(),
            main,
        })
    }
}

/// A sketch ready for arduino-cli (see [`prepare`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The sketch folder to compile, absolute.
    pub sketch: PathBuf,
    /// The build folder, in the cache.
    pub build: PathBuf,
    /// A folder for the include path: a lone file's own.
    pub include: Option<PathBuf>,
    /// The copies in a generated sketch folder, each with the file it copies.
    pub copies: Vec<(PathBuf, PathBuf)>,
}

/// The sketch folder that compiles `source` for `board`, with its build folder, in the
/// cache folder `cache` (see the [module documentation](self)). A lone file's sketch
/// folder is written there.
pub fn prepare(source: &Path, cache: &Path, board: &str) -> Result<Prepared, CompileError> {
    let absolute = std::path::absolute(source).map_err(|e| CompileError::io("find", source, &e))?;
    let name_of = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let in_place = |folder: PathBuf, name: &str| Prepared {
        build: entry(cache, name, &folder, board).join("build"),
        sketch: folder,
        include: None,
        copies: Vec::new(),
    };
    if absolute.is_dir() {
        check_folder(source)?;
        let name = name_of(&absolute);
        return Ok(in_place(absolute, &name));
    }
    let stem = absolute
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = absolute
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = absolute.parent().map(Path::to_path_buf).unwrap_or_default();
    // A sketch's main file: `<folder>/<folder>.ino`, as arduino-cli takes it.
    if extension == "ino" && name_of(&parent) == stem {
        return Ok(in_place(parent, &stem));
    }
    let kind = extension.to_ascii_lowercase();
    if !["ino", "cpp", "c"].contains(&kind.as_str()) {
        return Err(CompileError::NotSource {
            path: source.to_path_buf(),
        });
    }
    let name = sketch_name(&stem);
    let entry = entry(cache, &name, &absolute, board);
    let sketch = entry.join("sketch").join(&name);
    fs::create_dir_all(&sketch).map_err(|e| CompileError::io("create", &sketch, &e))?;
    let bytes = fs::read(&absolute).map_err(|e| CompileError::io("read", source, &e))?;
    if kind != "ino" {
        write_if_changed(&sketch.join(format!("{name}.ino")), b"")?;
    }
    let copy = sketch.join(format!("{name}.{kind}"));
    write_if_changed(&copy, &bytes)?;
    Ok(Prepared {
        sketch,
        build: entry.join("build"),
        include: Some(parent),
        copies: vec![(copy, absolute)],
    })
}

/// A sketch name arduino-cli takes (letters, digits, `_`, `-` and `.`, starting with a
/// letter or a digit, at most 63 characters) for a file named `stem`.
fn sketch_name(stem: &str) -> String {
    let mut name: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_-.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        name.insert(0, 's');
    }
    name.chars().take(63).collect()
}

/// The cache's folder for the sketch `name` at `path`, built for `board`.
fn entry(cache: &Path, name: &str, path: &Path, board: &str) -> PathBuf {
    // FNV-1a, 64 bits: stable from one version of Rust to the next.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let key = format!("{}\u{0}{board}", path.to_string_lossy());
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    cache
        .join("arduino")
        .join(format!("{}-{hash:016x}", sketch_name(name)))
}

/// Writes `bytes` to `path` unless it holds them already.
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), CompileError> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    fs::write(path, bytes).map_err(|e| CompileError::io("write", path, &e))
}

/// What running a program gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// Whether it exited with success.
    pub success: bool,
    /// Its standard output.
    pub stdout: Vec<u8>,
    /// Its standard error.
    pub stderr: Vec<u8>,
}

/// How arduino-cli is run: as a process ([`Processes`]), or, in tests, by a stand-in.
pub trait Runner: fmt::Debug + Send + Sync {
    /// Runs `program` with `args` and waits for it.
    fn run(&self, program: &Path, args: &[OsString]) -> io::Result<Ran>;

    /// Runs `program` with `args` in `folder`, without the variables `unset`, and waits
    /// for it (cargo, [`crate::cargo`]). A stand-in that does not care where it runs
    /// may leave this to [`Runner::run`].
    fn run_in(
        &self,
        folder: &Path,
        unset: &[&str],
        program: &Path,
        args: &[OsString],
    ) -> io::Result<Ran> {
        let _ = (folder, unset);
        self.run(program, args)
    }

    /// The same with the variables `vars`, telling `told` the pieces of its errors as they
    /// come: its lines, and what it draws over a line (cargo's progress). A stand-in may
    /// leave this to [`Runner::run_in`].
    fn run_in_told(
        &self,
        folder: &Path,
        unset: &[&str],
        program: &Path,
        args: &[OsString],
        vars: &[(&str, &str)],
        told: &mut dyn FnMut(&str),
    ) -> io::Result<Ran> {
        let _ = (vars, told);
        self.run_in(folder, unset, program, args)
    }

    /// Runs `program` with `args`, telling `told` each line of its standard output as it
    /// comes, and ends it when `stop` is set. A stand-in may leave this to [`Runner::run`].
    fn run_told(
        &self,
        program: &Path,
        args: &[OsString],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> io::Result<Ran> {
        let _ = (told, stop);
        self.run(program, args)
    }

    /// The same with the variables `vars`, telling the lines of its errors too, for a
    /// program that tells there how far it is (rustup's installer). A stand-in may leave
    /// this to [`Runner::run_told`].
    fn run_with(
        &self,
        program: &Path,
        args: &[OsString],
        vars: &[(&str, OsString)],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> io::Result<Ran> {
        let _ = vars;
        self.run_told(program, args, told, stop)
    }
}

/// Runs programs as processes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Processes;

impl Runner for Processes {
    fn run(&self, program: &Path, args: &[OsString]) -> io::Result<Ran> {
        let mut command = Command::new(program);
        let output = background(&mut command, 0).args(args).output()?;
        Ok(Ran {
            success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    fn run_in(
        &self,
        folder: &Path,
        unset: &[&str],
        program: &Path,
        args: &[OsString],
    ) -> io::Result<Ran> {
        let mut command = Command::new(program);
        command.args(args).current_dir(folder);
        for name in unset {
            command.env_remove(name);
        }
        command.envs(crate::cargo::environment(program));
        let output = background(&mut command, 0).output()?;
        Ok(Ran {
            success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    fn run_in_told(
        &self,
        folder: &Path,
        unset: &[&str],
        program: &Path,
        args: &[OsString],
        vars: &[(&str, &str)],
        told: &mut dyn FnMut(&str),
    ) -> io::Result<Ran> {
        let mut command = Command::new(program);
        command.args(args).current_dir(folder);
        for name in unset {
            command.env_remove(name);
        }
        command.envs(crate::cargo::environment(program));
        command.envs(vars.iter().copied());
        let mut child = background(&mut command, 0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (Some(mut out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(io::Error::other("it has no output"));
        };
        // Both are read at once: a full one would stop the program.
        let output = std::thread::spawn(move || {
            let mut said = Vec::new();
            out.read_to_end(&mut said).map(|_| said)
        });
        let mut err = BufReader::new(err);
        let mut stderr = Vec::new();
        let mut from = 0;
        loop {
            let piece = err.fill_buf()?;
            if piece.is_empty() {
                break;
            }
            let read = piece.len();
            stderr.extend_from_slice(piece);
            err.consume(read);
            while let Some(end) = stderr[from..]
                .iter()
                .position(|b| matches!(b, b'\r' | b'\n'))
            {
                told(&String::from_utf8_lossy(&stderr[from..from + end]));
                from += end + 1;
            }
        }
        // (cargo ends a piece with the next one's `\r`: the last has none.)
        told(&String::from_utf8_lossy(&stderr[from..]));
        let stdout = output
            .join()
            .map_err(|_| io::Error::other("its output could not be read"))??;
        Ok(Ran {
            success: child.wait()?.success(),
            stdout,
            stderr,
        })
    }

    fn run_told(
        &self,
        program: &Path,
        args: &[OsString],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> io::Result<Ran> {
        run_told(program, args, &[], told, stop)
    }

    fn run_with(
        &self,
        program: &Path,
        args: &[OsString],
        vars: &[(&str, OsString)],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> io::Result<Ran> {
        run_told(program, args, vars, told, stop)
    }
}

/// See [`Runner::run_told`]; with `vars`, see [`Runner::run_with`].
fn run_told(
    program: &Path,
    args: &[OsString],
    vars: &[(&str, OsString)],
    told: &mut dyn FnMut(&str),
    stop: &AtomicBool,
) -> io::Result<Ran> {
    let mut command = Command::new(program);
    command.envs(vars.iter().map(|(name, value)| (name, value)));
    let mut child = background(&mut command, 0)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(io::Error::other("it has no output"));
    };
    let (line, lines) = channel();
    let errors = (!vars.is_empty()).then(|| line.clone());
    std::thread::spawn(move || {
        let mut out = BufReader::new(out);
        let mut part = Vec::new();
        while out.read_until(b'\n', &mut part).is_ok_and(|n| n > 0) {
            if line.send((std::mem::take(&mut part), true)).is_err() {
                return;
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut said = Vec::new();
        let Some(tell) = errors else {
            let _ = err.read_to_end(&mut said);
            return said;
        };
        let mut err = BufReader::new(err);
        let mut part = Vec::new();
        while err.read_until(b'\n', &mut part).is_ok_and(|n| n > 0) {
            said.extend(&part);
            let _ = tell.send((std::mem::take(&mut part), false));
        }
        said
    });
    let mut stdout = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        match lines.recv_timeout(Duration::from_millis(50)) {
            Ok((line, is_output)) => {
                told(String::from_utf8_lossy(&line).trim());
                if is_output {
                    stdout.extend(line);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(Ran {
        success: child.wait()?.success(),
        stdout,
        stderr: errors.join().unwrap_or_default(),
    })
}

/// How firmware is compiled: what is not part of a netlist.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// arduino-cli's path, given (`--arduino-cli`).
    pub cli: Option<PathBuf>,
    /// The cache folder; None: [`cache_folder`]'s.
    pub cache: Option<PathBuf>,
    /// Where to look for arduino-cli; None: [`Lookup::system`]. `cli` comes first in
    /// either.
    pub lookup: Option<Lookup>,
    /// How to run it; None: [`Processes`].
    pub runner: Option<Arc<dyn Runner>>,
    /// Where a compile tells how far it is.
    pub progress: Progress,
}

impl Settings {
    /// arduino-cli, where these settings find it.
    fn cli(&self) -> Result<ArduinoCli, CompileError> {
        let mut lookup = self.lookup.clone().unwrap_or_else(|| Lookup::system(None));
        if self.cli.is_some() {
            lookup.given = self.cli.clone();
        }
        lookup.find()
    }

    /// Where these settings look for SimF's own copy of arduino-cli, which may not be there.
    /// None on a system for which SimF gets none.
    pub fn own_cli(&self) -> Option<PathBuf> {
        let lookup = self.lookup.clone();
        lookup.unwrap_or_else(|| Lookup::system(None)).own
    }
}

/// The versions of what compiled a program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Versions {
    /// arduino-cli's, if it could tell.
    pub cli: Option<String>,
    /// The core's (platform's): its id, such as `arduino:avr`, and version.
    pub platform: Option<(String, String)>,
    /// The compiler's: its tool's name, such as `avr-gcc`, and version.
    pub compiler: Option<(String, String)>,
}

impl fmt::Display for Versions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cli {
            Some(version) => write!(f, "arduino-cli {version}")?,
            None => f.write_str("arduino-cli of an unknown version")?,
        }
        for (name, version) in self.platform.iter().chain(&self.compiler) {
            write!(f, ", {name} {version}")?;
        }
        Ok(())
    }
}

/// A program compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    /// The source, as given.
    pub source: PathBuf,
    /// The board it was compiled for (its FQBN).
    pub board: String,
    /// The Intel HEX file arduino-cli wrote, without a boot loader (Espressif's boards
    /// have none: see [`flash_image`](Self::flash_image)).
    pub hex: PathBuf,
    /// The board's name, such as `Arduino UNO`.
    pub board_name: Option<String>,
    /// The board's microcontroller, such as `atmega328p`.
    pub mcu: Option<String>,
    /// The clock the program is compiled for (F_CPU), in hertz.
    pub f_cpu: Option<f64>,
    /// The bytes of flash and of SRAM the program takes.
    pub flash: Option<u64>,
    pub sram: Option<u64>,
    /// What compiled it.
    pub versions: Versions,
    /// The libraries it used.
    pub libraries: Vec<Used>,
}

impl Build {
    /// The program's ELF file, beside its `.hex`: its functions' names and addresses.
    pub fn elf(&self) -> PathBuf {
        self.hex.with_extension("elf")
    }

    /// For Espressif's boards, the file with the whole flash: the bootloader, the partition
    /// table and the program (`<sketch>.ino.merged.bin`).
    pub fn flash_image(&self) -> PathBuf {
        self.hex.with_extension("merged.bin")
    }

    /// What it was compiled for and with, for a message after "compiled `<source>`": `for
    /// arduino:avr:uno (Arduino UNO, atmega328p at 16 MHz) with arduino-cli 1.5.1,
    /// arduino:avr 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7: 752 bytes of flash, 9 of
    /// SRAM`.
    pub fn summary(&self) -> String {
        let chip = match (&self.mcu, self.f_cpu) {
            (Some(mcu), Some(f)) => format!(", {mcu} at {}", frequency(f)),
            (Some(mcu), None) => format!(", {mcu}"),
            _ => String::new(),
        };
        let size = match (self.flash, self.sram) {
            (Some(flash), Some(sram)) => format!(": {flash} bytes of flash, {sram} of SRAM"),
            _ => String::new(),
        };
        format!(
            "for {} ({}{chip}) with {}{size}",
            self.board,
            self.board_name.as_deref().unwrap_or("board"),
            self.versions
        )
    }
}

/// A frequency for a message: `16 MHz`, `32.768 kHz`, `500 Hz`.
pub fn frequency(hz: f64) -> String {
    let (scale, unit) = if hz >= 1e6 {
        (1e6, "MHz")
    } else if hz >= 1e3 {
        (1e3, "kHz")
    } else {
        (1.0, "Hz")
    };
    let value = (hz / scale * 1e6).round() / 1e6;
    format!("{value} {unit}")
}

/// arduino-cli, ready to compile: see the [module documentation](self).
#[derive(Debug)]
pub struct Compiler {
    cli: ArduinoCli,
    cache: PathBuf,
    runner: Arc<dyn Runner>,
    version: OnceLock<Option<String>>,
    progress: Progress,
}

impl Compiler {
    /// arduino-cli as `settings` find it, and the cache folder.
    pub fn new(settings: &Settings) -> Result<Self, CompileError> {
        let cli = settings.cli()?;
        let cache = settings
            .cache
            .clone()
            .or_else(|| cache_folder(|name| std::env::var_os(name)))
            .ok_or(CompileError::NoCache)?;
        let runner = settings
            .runner
            .clone()
            .unwrap_or_else(|| Arc::new(Processes));
        Ok(Self {
            progress: settings.progress.clone(),
            ..Self::with(cli, cache, runner)
        })
    }

    /// `cli`, building in `cache`, run by `runner`.
    /// A relative `cache` is taken from the working folder now, so that the copies'
    /// paths, which the compiler's messages name, are absolute as arduino-cli gives them.
    pub fn with(cli: ArduinoCli, cache: PathBuf, runner: Arc<dyn Runner>) -> Self {
        let cache = std::path::absolute(&cache).unwrap_or(cache);
        Self {
            cli,
            cache,
            runner,
            version: OnceLock::new(),
            progress: Progress::default(),
        }
    }

    /// The arduino-cli it runs.
    pub fn cli(&self) -> &ArduinoCli {
        &self.cli
    }

    /// arduino-cli's version, asked once.
    fn version(&self) -> Option<String> {
        self.version
            .get_or_init(|| {
                let args = ["version", "--format", "json"].map(OsString::from);
                let ran = self.runner.run(&self.cli.program, &args).ok()?;
                let value: Value = serde_json::from_slice(&ran.stdout).ok()?;
                value.get("VersionString")?.as_str().map(str::to_string)
            })
            .clone()
    }

    /// The command line that compiles `prepared` for `board` in the folder `build`, with
    /// `options` more.
    fn arguments(
        &self,
        prepared: &Prepared,
        board: &str,
        build: &Path,
        options: &[&str],
    ) -> Vec<OsString> {
        let mut args: Vec<OsString> = ["compile", "--fqbn", board, "--build-path"]
            .into_iter()
            .map(OsString::from)
            .collect();
        args.push(build.into());
        args.extend(["--format", "json"].map(OsString::from));
        args.extend(options.iter().map(OsString::from));
        if let Some(config) = &self.cli.config {
            args.push("--config-file".into());
            args.push(config.clone().into_os_string());
        }
        if let Some(include) = &prepared.include {
            // Quoted whole, as arduino-cli splits its recipes' arguments.
            let flag = format!("\"-I{}\"", include.display());
            for language in ["c", "cpp"] {
                args.push("--build-property".into());
                args.push(format!("compiler.{language}.extra_flags={flag}").into());
            }
        }
        args.push(prepared.sketch.clone().into_os_string());
        args
    }

    /// Runs arduino-cli with `args`, which build in `folder`, telling `building` how far it
    /// is.
    fn run_watched(
        &self,
        args: &[OsString],
        folder: &Path,
        building: &Building<'_>,
    ) -> Result<Ran, CompileError> {
        std::thread::scope(|scope| {
            let mut watched = Watched::new(folder);
            // Dropped when arduino-cli ends (or panics), which ends the watching.
            let (_running, over) = channel::<()>();
            scope.spawn(move || {
                while over.recv_timeout(LOOKS) == Err(RecvTimeoutError::Timeout) {
                    building.done(watched.done(Instant::now()));
                }
            });
            self.run(args)
        })
    }

    /// Runs arduino-cli with `args`.
    fn run(&self, args: &[OsString]) -> Result<Ran, CompileError> {
        let ran = self.runner.run(&self.cli.program, args);
        ran.map_err(|e| CompileError::Run {
            program: self.cli.program.clone(),
            error: e.to_string(),
        })
    }

    /// Compiles `source` (a sketch folder, a `.ino`, `.cpp` or `.c`) for `board`, an
    /// FQBN such as `arduino:avr:uno`.
    pub fn compile(&self, source: &Path, board: &str) -> Result<Build, CompileError> {
        let prepared = prepare(source, &self.cache, board)?;
        let args = self.arguments(&prepared, board, &prepared.build, &[]);
        let ran = {
            let building = self.progress.begin(source);
            let _one_at_a_time = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            self.run_watched(&args, &prepared.build, &building)
        }?;
        let stdout = String::from_utf8_lossy(&ran.stdout);
        let unreadable = || {
            let stderr = String::from_utf8_lossy(&ran.stderr);
            let said: Vec<&str> = [stdout.trim(), stderr.trim()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            CompileError::Unreadable {
                program: self.cli.program.clone(),
                output: said.join("\n"),
            }
        };
        let report = Report::parse(&stdout).ok_or_else(unreadable)?;
        let versions = Versions {
            cli: self.version(),
            platform: report.platform.clone(),
            compiler: report.compiler(),
        };
        if !report.success {
            let folder = if source.is_dir() {
                source
            } else {
                source.parent().unwrap_or(Path::new(""))
            };
            let shown = |file: &str| shown(file, &prepared, source, folder);
            let mut details = report.failure(&shown, &prepared, source);
            if report.diagnostics.is_empty()
                && let Some(Missing::Platform(platform)) = missing(&details)
            {
                return Err(CompileError::NoPlatform {
                    source: source.to_path_buf(),
                    board: board.to_string(),
                    platform,
                });
            }
            if report.diagnostics.is_empty()
                && report.compiler_err.trim().is_empty()
                && details.contains("exit status")
            {
                details += &format!(
                    "\n(arduino-cli gave no compiler message; `arduino-cli compile -v --fqbn {board} \"{}\"` shows the step that failed)",
                    prepared.sketch.display()
                );
            }
            return Err(CompileError::Failed {
                source: source.to_path_buf(),
                board: board.to_string(),
                versions: versions.to_string(),
                details,
            });
        }
        let project = report
            .property("build.project_name")
            .ok_or_else(unreadable)?;
        Ok(Build {
            source: source.to_path_buf(),
            board: board.to_string(),
            hex: prepared.build.join(format!("{project}.hex")),
            board_name: report.property("name").map(str::to_string),
            mcu: report.property("build.mcu").map(str::to_string),
            f_cpu: report.f_cpu(),
            flash: report.flash,
            sram: report.sram,
            versions,
            libraries: report.libraries.clone(),
        })
    }
}

/// How a compiler's message names `file`: a copy as the file it copies (`source`), a
/// file of the sketch folder under `folder` (the folder as given), others as they are.
///
/// A path is compared as written, and else as the file system resolves it, so that
/// another spelling of the same file (resolved links, `..`, another case on Windows)
/// is the same file.
fn shown(file: &str, prepared: &Prepared, source: &Path, folder: &Path) -> String {
    let path = Path::new(file);
    let resolved = |p: &Path| fs::canonicalize(p).ok();
    let file_resolved = resolved(path);
    let same = |p: &Path| p == path || file_resolved.is_some() && resolved(p) == file_resolved;
    if prepared.copies.iter().any(|(copy, _)| same(copy)) {
        return source.display().to_string();
    }
    if prepared.copies.is_empty() {
        // Resolved first, so that a `..` in the path given does not stay in the rest.
        let rest = match (&file_resolved, resolved(&prepared.sketch)) {
            (Some(file), Some(sketch)) => file.strip_prefix(sketch).ok().map(Path::to_path_buf),
            _ => path
                .strip_prefix(&prepared.sketch)
                .ok()
                .map(Path::to_path_buf),
        };
        if let Some(rest) = rest {
            return folder.join(rest).display().to_string();
        }
    }
    file.to_string()
}

/// One of the compiler's messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Diagnostic {
    severity: String,
    file: String,
    line: u64,
    column: u64,
    message: String,
    /// The lines that come before it, such as "In function 'void setup()':", with their
    /// files.
    context: Vec<(String, String)>,
}

/// What `arduino-cli compile --format json` says.
#[derive(Debug, Clone, Default, PartialEq)]
struct Report {
    success: bool,
    properties: Vec<(String, String)>,
    platform: Option<(String, String)>,
    flash: Option<u64>,
    sram: Option<u64>,
    libraries: Vec<Used>,
    diagnostics: Vec<Diagnostic>,
    compiler_err: String,
    error: Option<String>,
}

impl Report {
    fn parse(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let text_of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
        let mut report = Report {
            success: value.get("success")?.as_bool()?,
            compiler_err: text_of(&value, "compiler_err").unwrap_or_default(),
            error: text_of(&value, "error"),
            ..Report::default()
        };
        let Some(builder) = value.get("builder_result").filter(|b| b.is_object()) else {
            return Some(report);
        };
        let list = |key: &str| {
            builder
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        report.properties = list("build_properties")
            .iter()
            .filter_map(|p| {
                let (k, v) = p.as_str()?.split_once('=')?;
                Some((k.to_string(), v.to_string()))
            })
            .collect();
        report.platform = builder
            .get("build_platform")
            .and_then(|p| Some((text_of(p, "id")?, text_of(p, "version")?)));
        report.libraries = libraries::used(builder);
        for section in list("executable_sections_size") {
            let size = section.get("size").and_then(Value::as_u64);
            match section.get("name").and_then(Value::as_str) {
                Some("text") => report.flash = size,
                Some("data") => report.sram = size,
                _ => {}
            }
        }
        report.diagnostics = list("diagnostics")
            .iter()
            .map(|d| Diagnostic {
                severity: text_of(d, "severity").unwrap_or_default(),
                file: text_of(d, "file").unwrap_or_default(),
                line: d.get("line").and_then(Value::as_u64).unwrap_or(0),
                column: d.get("column").and_then(Value::as_u64).unwrap_or(0),
                message: text_of(d, "message").unwrap_or_default(),
                context: d
                    .get("context")
                    .and_then(Value::as_array)
                    .map(|c| {
                        c.iter()
                            .map(|x| {
                                (
                                    text_of(x, "file").unwrap_or_default(),
                                    text_of(x, "message").unwrap_or_default(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect();
        Some(report)
    }

    fn property(&self, key: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// F_CPU, written as a C constant such as `16000000L`.
    fn f_cpu(&self) -> Option<f64> {
        let text = self.property("build.f_cpu")?;
        let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }

    /// The compiler's tool and version: of the tools whose folder holds the compiler,
    /// the one whose name is another's with a version after it
    /// (`runtime.tools.avr-gcc-7.3.0-atmel3.6.1-arduino7.path` beside
    /// `runtime.tools.avr-gcc.path`).
    fn compiler(&self) -> Option<(String, String)> {
        let path = self.property("compiler.path")?;
        let names: Vec<&str> = self
            .properties
            .iter()
            .filter(|(_, v)| !v.is_empty() && path.starts_with(v.as_str()))
            .filter_map(|(k, _)| k.strip_prefix("runtime.tools.")?.strip_suffix(".path"))
            .collect();
        names.iter().find_map(|versioned| {
            names.iter().find_map(|tool| {
                let version = versioned.strip_prefix(tool)?.strip_prefix('-')?;
                Some((tool.to_string(), version.to_string()))
            })
        })
    }

    /// Why it failed: each diagnostic with its file, line and column, after the lines
    /// that give its context; else what the compiler wrote (a linker's errors), else
    /// arduino-cli's error.
    fn failure(
        &self,
        shown: &dyn Fn(&str) -> String,
        prepared: &Prepared,
        source: &Path,
    ) -> String {
        if !self.diagnostics.is_empty() {
            let mut lines: Vec<String> = Vec::new();
            let mut context: Option<String> = None;
            for d in &self.diagnostics {
                for (file, message) in &d.context {
                    let line = format!("{}: {message}", shown(file));
                    if context.as_ref() != Some(&line) {
                        lines.push(line.clone());
                        context = Some(line);
                    }
                }
                let mut message = d.message.lines();
                lines.push(format!(
                    "{}:{}:{}: {}: {}",
                    shown(&d.file),
                    d.line,
                    d.column,
                    match d.severity.to_ascii_lowercase().as_str() {
                        // As gcc writes it.
                        "fatal" => "fatal error",
                        severity => severity,
                    },
                    message.next().unwrap_or("")
                ));
                lines.extend(message.map(str::to_string));
            }
            return lines.join("\n");
        }
        let written = self.compiler_err.replace("\r\n", "\n");
        if !written.trim().is_empty() {
            let mut text = written.trim_end().to_string();
            for (copy, _) in &prepared.copies {
                text = text.replace(&copy.display().to_string(), &source.display().to_string());
            }
            return text;
        }
        self.error
            .clone()
            .unwrap_or_else(|| "arduino-cli gave no reason".to_string())
    }
}

/// Why firmware could not be compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// A path given for arduino-cli does not exist.
    Missing {
        /// What gave it: `--arduino-cli` or the variable.
        by: &'static str,
        path: PathBuf,
    },
    /// arduino-cli is nowhere SimF looks.
    NotFound {
        /// The IDE's places it looked in, after `PATH`.
        looked: Vec<PathBuf>,
    },
    /// No cache folder.
    NoCache,
    /// A folder without its main `.ino`.
    NotSketch { folder: PathBuf, main: String },
    /// A file that is not source code arduino-cli compiles.
    NotSource { path: PathBuf },
    /// A file or folder SimF could not read or write.
    Io {
        what: &'static str,
        path: PathBuf,
        error: String,
    },
    /// arduino-cli could not be run.
    Run { program: PathBuf, error: String },
    /// arduino-cli's output is not what SimF reads.
    Unreadable { program: PathBuf, output: String },
    /// arduino-cli refused a library command, in its own words.
    Refused { said: String },
    /// The platform of the board is not installed.
    NoPlatform {
        source: PathBuf,
        board: String,
        platform: String,
    },
    /// The compile failed.
    Failed {
        source: PathBuf,
        board: String,
        versions: String,
        /// The compiler's errors, one per line.
        details: String,
    },
}

impl CompileError {
    fn io(what: &'static str, path: &Path, error: &io::Error) -> Self {
        CompileError::Io {
            what,
            path: path.to_path_buf(),
            error: error.to_string(),
        }
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompileError::Missing { by, path } => {
                write!(f, "{by} names `{}`, which does not exist", path.display())
            }
            CompileError::NotFound { looked } => {
                write!(
                    f,
                    "{NOT_FOUND}, and SimF compiles source code with it: \
                     Help › Set up Arduino boards… in SimF's window gets it, or install \
                     arduino-cli (https://arduino.github.io/arduino-cli/latest/installation/) or \
                     the Arduino IDE 2, which has a copy of it, then the core of your board \
                     (`arduino-cli core update-index`, then `arduino-cli core install arduino:avr`, or \
                     `esp32:esp32` for an ESP32). \
                     If it is installed elsewhere, give its path with `--arduino-cli` or in the \
                     variable {VARIABLE}. SimF looked in PATH"
                )?;
                let places: Vec<String> = looked
                    .iter()
                    .map(|p| format!("`{}`", p.display()))
                    .collect();
                match places.split_last() {
                    None => f.write_str("."),
                    Some((last, [])) => write!(f, " and {last}."),
                    Some((last, rest)) => write!(f, ", {} and {last}.", rest.join(", ")),
                }
            }
            CompileError::NoCache => write!(
                f,
                "SimF finds no folder for its cache: set the variable {CACHE_VARIABLE} to one"
            ),
            CompileError::NotSketch { folder, main } => write!(
                f,
                "the folder `{}` is not an Arduino sketch: it has no `{main}`",
                folder.display()
            ),
            CompileError::NotSource { path } => write!(
                f,
                "`{}` is not source code arduino-cli compiles: a sketch folder, a `.ino`, a \
                 `.cpp` or a `.c`",
                path.display()
            ),
            CompileError::Io { what, path, error } => {
                write!(f, "cannot {what} `{}`: {error}", path.display())
            }
            CompileError::Run { program, error } => {
                write!(
                    f,
                    "cannot run arduino-cli (`{}`): {error}",
                    program.display()
                )
            }
            CompileError::Unreadable { program, output } => write!(
                f,
                "arduino-cli (`{}`) gave an output SimF cannot read: {output}",
                program.display()
            ),
            CompileError::Refused { said } => f.write_str(said),
            CompileError::NoPlatform {
                source,
                board,
                platform,
            } => write!(
                f,
                "`{}` is for the board {board}, whose platform `{platform}` is not installed: \
                 Help › Set up Arduino boards… in SimF's window installs it, or run \
                 `arduino-cli core update-index`, then `arduino-cli core install {platform}`",
                source.display()
            ),
            CompileError::Failed {
                source,
                board,
                versions,
                details,
            } => write!(
                f,
                "arduino-cli could not compile `{}` for {board} ({versions}):\n{details}",
                source.display()
            ),
        }
    }
}

impl std::error::Error for CompileError {}
