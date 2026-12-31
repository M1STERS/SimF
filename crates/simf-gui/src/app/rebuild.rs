//! Rebuild on save: the window looks at the modification times of the schematic's
//! firmware once a second (no file-watching crate: the standard library is enough).
//! A change during a live run stops it and starts it again from 0 s, as an upload
//! resets the board; while nothing runs, source code is built in the background and the
//! build only reports.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

use simf_netlist::arduino::{Compiler, Used, is_source};
use simf_netlist::progress::Progress;
use simf_schematic::{Catalog, ItemId, PartKind, Schematic};

use super::SimfApp;
use crate::cargo_project;
use crate::run::State;
use crate::runner::{RunProblem, listed};

/// How often the files are looked at.
pub(super) const EVERY: Duration = Duration::from_secs(1);

/// The kinds of file a sketch is made of: a change to any of them beside the source
/// changes the build.
pub(super) const SKETCH_FILES: [&str; 6] = ["ino", "cpp", "c", "h", "hpp", "s"];

/// A file a part's parameter names, and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firmware {
    /// The part.
    pub part: ItemId,
    /// The part's name.
    pub name: String,
    /// The file or folder the parameter names, from the schematic's folder.
    pub path: PathBuf,
    /// The board a source is compiled for.
    pub board: String,
    /// The files whose changes change it: the file itself; for source code, every
    /// sketch file of its folder.
    pub files: Vec<PathBuf>,
}

/// The files the parameters marked `file = true` of the parts of `schematic` name,
/// read from `folder`.
pub fn firmware_files(schematic: &Schematic, catalog: &Catalog, folder: &Path) -> Vec<Firmware> {
    let mut found = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(component) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(component) else {
            continue;
        };
        let given = |name: &str| {
            part.parameters
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.trim().to_string())
        };
        let board = given("board")
            .or_else(|| {
                def.parameter("board")
                    .and_then(|p| p.default.as_ref())
                    .map(|d| d.text.trim().to_string())
            })
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| simf_netlist::DEFAULT_BOARD.to_string());
        for p in def.parameters.iter().filter(|p| p.file) {
            let value = given(&p.name)
                .or_else(|| p.default.as_ref().map(|d| d.text.trim().to_string()))
                .unwrap_or_default();
            if value.is_empty() {
                continue;
            }
            let path = folder.join(&value);
            found.push(Firmware {
                part: part.id,
                name: part.name.clone(),
                board: board.clone(),
                files: watched(&path),
                path,
            });
        }
    }
    found
}

/// The files whose changes change what `path` builds: a Cargo project's (see
/// [`cargo_files`]); a sketch folder's sketch files; a source file and the sketch files
/// beside it; any other file itself.
fn watched(path: &Path) -> Vec<PathBuf> {
    if is_cargo(path) {
        return cargo_files(path);
    }
    let folder = if path.is_dir() {
        Some(path)
    } else if is_source(path) {
        path.parent()
    } else {
        None
    };
    let Some(folder) = folder else {
        return vec![path.to_path_buf()];
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| SKETCH_FILES.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    if !path.is_dir() && !files.iter().any(|f| f == path) {
        files.push(path.to_path_buf());
    }
    files.sort();
    files
}

/// The files of a Cargo project at its top that change its build: its manifest, lock,
/// build script, cargo configuration and toolchain file.
const CARGO_FILES: [&str; 7] = [
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    ".cargo/config.toml",
    ".cargo/config",
    "rust-toolchain.toml",
    "rust-toolchain",
];

/// Whether `path` is a Cargo project: a folder with a `Cargo.toml`, which cargo builds.
pub fn is_cargo(path: &Path) -> bool {
    path.is_dir() && path.join("Cargo.toml").is_file()
}

/// The files of the Cargo project `folder` whose changes change its build: those of
/// [`CARGO_FILES`] it has, its linker scripts (`*.x`) at its top, every `.rs` file under
/// `src/`, and those of its workspace and of the folders above
/// ([`cargo_project::files_above`]), sorted.
fn cargo_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = CARGO_FILES
        .iter()
        .map(|f| folder.join(f))
        .filter(|p| p.is_file())
        .collect();
    files.extend(
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "x")),
    );
    let mut folders = vec![folder.join("src")];
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
            {
                files.push(path);
            }
        }
    }
    files.extend(cargo_project::files_above(folder));
    files.sort();
    files
}

/// The parts of `firmware`, each once, for a sentence: `U1`, `U1 and U2`, `U1, U2 and U3`.
fn names(firmware: &[Firmware]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for f in firmware {
        if !names.contains(&f.name.as_str()) {
            names.push(&f.name);
        }
    }
    match names.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The modification times seen so far.
#[derive(Debug, Default)]
pub(super) struct Watch {
    stamps: HashMap<PathBuf, Option<SystemTime>>,
    /// When the files were last looked at.
    pub(super) last: Option<Instant>,
    /// A background build going on: its report.
    build: Option<Receiver<Report>>,
    /// What the status line said when it began, and says now, and how far it is.
    saying: Option<(String, String, Progress)>,
    /// A build has started, or was going on, since the files were last looked at: a
    /// `Cargo.lock` that changed is the one it wrote.
    built: bool,
}

impl Watch {
    /// A build starts: cargo may write a `Cargo.lock` that is out of date.
    pub(super) fn build_starts(&mut self) {
        self.built = true;
    }

    /// The files of `files` whose modification time changed since they were last
    /// looked at (a file seen for the first time has not changed; one that appears or
    /// disappears has). A `Cargo.lock` is left out if a build goes on (`building`), or
    /// did since then: what a build writes must not start the next one.
    pub(super) fn changed<'a>(
        &mut self,
        files: impl IntoIterator<Item = &'a Path>,
        building: bool,
    ) -> Vec<PathBuf> {
        let built = std::mem::replace(&mut self.built, building) || building;
        let mut changed = Vec::new();
        for file in files {
            let stamp = std::fs::metadata(file).and_then(|m| m.modified()).ok();
            match self.stamps.insert(file.to_path_buf(), stamp) {
                Some(before) if before != stamp && !(built && file.ends_with("Cargo.lock")) => {
                    changed.push(file.to_path_buf());
                }
                _ => {}
            }
        }
        changed
    }
}

/// What a background build found.
#[derive(Debug)]
enum Report {
    Built(String, Vec<(PathBuf, Vec<Used>)>),
    Failed { part: ItemId, message: String },
}

impl SimfApp {
    /// A run starts, which builds the firmware as the files are now: what changed until
    /// now starts nothing else, and a build going on in the background reports nothing
    /// more (the run says the same, of newer files).
    pub(super) fn run_builds(&mut self) {
        let folder = self.document.folder();
        let firmware = firmware_files(self.document.schematic(), &self.catalog, &folder);
        let files = firmware.iter().flat_map(|f| &f.files);
        self.watch.changed(files.map(PathBuf::as_path), true);
        self.watch.build = None;
        self.watch.build_starts();
        self.code_build_starts();
    }

    /// Looks at the schematic's firmware files now (the window does it once a
    /// second): a change restarts a live run, or builds the source in the background
    /// while nothing runs.
    pub fn check_firmware(&mut self) {
        self.watch.last = Some(Instant::now());
        // While a library or a crate changes, a file cargo edits is not finished: the look
        // after it sees all that changed, and builds once.
        if self.text.is_some() || self.waves_only || self.libraries_changing() {
            return;
        }
        let folder = self.document.folder();
        let firmware = firmware_files(self.document.schematic(), &self.catalog, &folder);
        let building = self.watch.build.is_some()
            || self.running.is_some()
            || self
                .live_status()
                .is_some_and(|s| s.state == State::Starting);
        let changed = self.watch.changed(
            firmware
                .iter()
                .flat_map(|f| f.files.iter().map(PathBuf::as_path)),
            building,
        );
        let Some(first) = changed.first() else {
            return;
        };
        let name = first.file_name().map_or_else(
            || first.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if self.live.is_some() {
            // As an upload resets the board: the run starts again from 0 s, built anew.
            self.live = None;
            self.play_again();
            if self.live.is_some() {
                self.status = Some(format!("{name} changed: rebuilt, run restarted"));
            }
            return;
        }
        if self.running.is_some() {
            self.status = Some(format!("{name} changed: the next run builds it"));
            return;
        }
        let sources: Vec<Firmware> = firmware
            .into_iter()
            .filter(|f| {
                (is_source(&f.path) || is_cargo(&f.path))
                    && f.files.iter().any(|p| changed.contains(p))
            })
            .collect();
        if sources.is_empty() {
            self.status = Some(format!("{name} changed: the next run loads it"));
            return;
        }
        let status = if sources.iter().all(|f| is_cargo(&f.path)) {
            format!(
                "{name} changed: building {}'s firmware with cargo…",
                names(&sources)
            )
        } else {
            format!("{name} changed: building…")
        };
        let (send, receive) = channel();
        let progress = Progress::default();
        let (arduino, cargo) = self.builders(&progress);
        std::thread::spawn(move || {
            // arduino-cli only when a sketch is built: a Rust project needs none.
            let mut compiler = None;
            for f in sources {
                let report = if is_cargo(&f.path) {
                    match cargo.builder().and_then(|b| b.build(&f.path)) {
                        Ok(programs) => {
                            let s = if programs.len() == 1 { "" } else { "s" };
                            let count = programs.len();
                            let said = format!("{}: built with cargo, {count} program{s}", f.name);
                            Report::Built(said, Vec::new())
                        }
                        Err(e) => Report::Failed {
                            part: f.part,
                            message: format!("part `{}`: {e}", f.name),
                        },
                    }
                } else {
                    if compiler.is_none() {
                        match Compiler::new(&arduino) {
                            Ok(c) => compiler = Some(c),
                            Err(e) => {
                                let _ = send.send(Report::Failed {
                                    part: f.part,
                                    message: e.to_string(),
                                });
                                return;
                            }
                        }
                    }
                    let compiler = compiler.as_ref().expect("made");
                    match compiler.compile(&f.path, &f.board) {
                        Ok(build) => {
                            let said = format!("{}: built, {}", f.name, build.summary());
                            Report::Built(said, vec![(f.path.clone(), build.libraries)])
                        }
                        Err(e) => Report::Failed {
                            part: f.part,
                            message: format!("part `{}`: {e}", f.name),
                        },
                    }
                };
                if send.send(report).is_err() {
                    return;
                }
            }
        });
        self.watch.build = Some(receive);
        self.watch.build_starts();
        self.code_build_starts();
        // The last build's errors go: this build lists its own.
        self.problems.clear();
        self.problems_revision = None;
        self.watch.saying = Some((status.clone(), status.clone(), progress));
        self.status = Some(status);
    }

    /// What the status line says while Play builds the schematic's Cargo projects
    /// (cargo runs before the live run starts, and its first build of a project downloads
    /// and compiles every crate it uses), if it has any.
    pub(super) fn cargo_status(&self) -> Option<String> {
        let folder = self.document.folder();
        let projects: Vec<Firmware> =
            firmware_files(self.document.schematic(), &self.catalog, &folder)
                .into_iter()
                .filter(|f| is_cargo(&f.path))
                .collect();
        if projects.is_empty() {
            return None;
        }
        let mut status = format!("Building {}'s firmware with cargo…", names(&projects));
        let home = cargo_project::home();
        // A project whose folder cannot be told (`None`) is not said to be new.
        if projects.iter().any(|f| {
            cargo_project::target_folder(&f.path, home.as_deref()).is_some_and(|t| !t.is_dir())
        }) {
            status.push_str(" (the first build downloads its crates once: it may take minutes)");
        }
        Some(status)
    }

    /// Takes the background build's reports; looks at the files when they are due.
    pub(super) fn poll_firmware(&mut self) {
        if let Some(receive) = &self.watch.build {
            loop {
                match receive.try_recv() {
                    Ok(Report::Built(summary, libraries)) => {
                        self.status = Some(summary);
                        self.library_pane.built(libraries);
                    }
                    Ok(Report::Failed { part, message }) => {
                        let mut problem = RunProblem::new(message);
                        problem.items.insert(part);
                        // Each board's errors, after the ones before.
                        let first = listed(problem);
                        self.status = Some(format!("Error: {}", first[0].message));
                        self.problems.extend(first);
                        self.problems_revision = Some(self.document.revision());
                        self.drawer = super::Drawer::Messages;
                        self.drawer_open = Some(true);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.watch.build = None;
                        break;
                    }
                }
            }
        }
        if self.watch.build.is_none() {
            self.watch.saying = None;
        }
        // How far the build is, unless the status line says something else by now.
        if let Some((began, shown, progress)) = &mut self.watch.saying
            && self.status.as_ref() == Some(shown)
            && let Some(percent) = progress.now().and_then(|step| step.percent())
        {
            *shown = format!("{began} {percent} %");
            self.status = Some(shown.clone());
        }
        if self.watch.last.is_none_or(|t| t.elapsed() >= EVERY) {
            self.check_code();
            self.check_firmware();
        }
    }

    /// Whether a background build goes on (for tests).
    pub fn is_building(&self) -> bool {
        self.watch.build.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_a_new_modification_time() {
        let dir = std::env::temp_dir().join(format!("simf-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.hex");
        std::fs::write(&file, "1").unwrap();
        let mut watch = Watch::default();
        assert!(
            watch.changed([file.as_path()], false).is_empty(),
            "first look"
        );
        assert!(
            watch.changed([file.as_path()], false).is_empty(),
            "unchanged"
        );
        let later = SystemTime::now() + Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(
            watch.changed([file.as_path()], false),
            std::slice::from_ref(&file)
        );
        assert!(watch.changed([file.as_path()], false).is_empty());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            watch.changed([file.as_path()], false),
            std::slice::from_ref(&file),
            "gone"
        );
    }

    #[test]
    fn a_sketch_is_watched_with_the_files_beside_it() {
        let dir = std::env::temp_dir().join(format!("simf-watched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sketch = dir.join("blink");
        std::fs::create_dir_all(&sketch).unwrap();
        for f in ["blink.ino", "pins.h", "notes.txt", "util.CPP"] {
            std::fs::write(sketch.join(f), "").unwrap();
        }
        let expected = vec![
            sketch.join("blink.ino"),
            sketch.join("pins.h"),
            sketch.join("util.CPP"),
        ];
        assert_eq!(watched(&sketch), expected);
        assert_eq!(watched(&sketch.join("blink.ino")), expected);
        assert_eq!(watched(&dir.join("fw.hex")), [dir.join("fw.hex")]);
    }

    /// A folder `test` of its own with these files (path, text).
    fn tree(test: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simf-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    /// The files under `dir` that `project` watches, relative to `dir`, with `/`.
    fn watched_in(dir: &Path, project: &Path) -> Vec<String> {
        let mut files: Vec<String> = watched(project)
            .iter()
            .filter_map(|f| f.strip_prefix(dir).ok())
            .map(|f| f.display().to_string().replace('\\', "/"))
            .collect();
        files.sort();
        files
    }

    const PACKAGE: &str = "[package]\nname = \"fw\"\nversion = \"0.1.0\"\n";

    #[test]
    fn a_lock_is_a_change_only_when_no_build_wrote_it() {
        let dir = tree("lock", &[("Cargo.lock", "0"), ("main.rs", "0")]);
        let (lock, main) = (dir.join("Cargo.lock"), dir.join("main.rs"));
        let mut time = SystemTime::now();
        let mut save = |file: &Path| {
            time += std::time::Duration::from_secs(5);
            let file = std::fs::File::options().write(true).open(file).unwrap();
            file.set_modified(time).unwrap();
        };
        let mut watch = Watch::default();
        let look = |watch: &mut Watch, building: bool| {
            watch.changed([lock.as_path(), main.as_path()], building)
        };
        assert!(look(&mut watch, false).is_empty());
        save(&lock);
        assert_eq!(look(&mut watch, false), std::slice::from_ref(&lock));
        // During a build, only the source is a change.
        watch.build_starts();
        save(&lock);
        save(&main);
        assert_eq!(look(&mut watch, true), std::slice::from_ref(&main));
        // Written after that look, by a build that has ended since.
        save(&lock);
        assert!(look(&mut watch, false).is_empty());
        // A build shorter than the time between two looks.
        watch.build_starts();
        save(&lock);
        assert!(look(&mut watch, false).is_empty());
        save(&lock);
        assert_eq!(look(&mut watch, false), std::slice::from_ref(&lock));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_workspace_member_is_watched_with_its_roots_files() {
        let dir = tree(
            "watched-member",
            &[
                ("ws/Cargo.toml", "[workspace]\nmembers = [\"boards/*\"]\n"),
                ("ws/Cargo.lock", ""),
                ("ws/README.md", ""),
                ("ws/src/lib.rs", ""),
                ("ws/x/notes.txt", ""),
                ("ws/.cargo/config.toml", ""),
                (".cargo/config", ""),
                ("ws/rust-toolchain.toml", ""),
                ("ws/boards/fw/Cargo.toml", PACKAGE),
                ("ws/boards/fw/src/main.rs", ""),
                ("Cargo.toml", PACKAGE),
            ],
        );
        let member = dir.join("ws/boards/fw");
        let expected = [
            ".cargo/config",
            "ws/.cargo/config.toml",
            "ws/Cargo.lock",
            "ws/Cargo.toml",
            "ws/boards/fw/Cargo.toml",
            "ws/boards/fw/src/main.rs",
            "ws/rust-toolchain.toml",
        ];
        assert_eq!(watched_in(&dir, &member), expected);
        // Named through `..`, as a schematic beside it may.
        assert_eq!(
            watched(&dir.join("ws/x/../boards/fw"))
                .iter()
                .filter(|f| f.ends_with("Cargo.lock"))
                .count(),
            1
        );
        // The root itself has each of its files once.
        std::fs::write(
            dir.join("ws/boards/fw/Cargo.toml"),
            format!("{PACKAGE}[workspace]\n"),
        )
        .unwrap();
        assert_eq!(
            watched_in(&dir, &member),
            [
                ".cargo/config",
                "ws/.cargo/config.toml",
                "ws/boards/fw/Cargo.toml",
                "ws/boards/fw/src/main.rs",
                "ws/rust-toolchain.toml",
            ]
        );
    }

    #[test]
    fn a_folder_above_that_is_no_workspace_of_the_project_gives_only_its_settings() {
        let dir = tree(
            "watched-above",
            &[
                // Excluded from the first workspace, a member of the one above by name.
                ("a/Cargo.toml", "[workspace]\nexclude = [\"fw\"]\n"),
                ("a/Cargo.lock", ""),
                ("a/.cargo/config.toml", ""),
                ("a/fw/Cargo.toml", PACKAGE),
                // A package above, no workspace.
                ("b/Cargo.toml", PACKAGE),
                ("b/Cargo.lock", ""),
                ("b/fw/Cargo.toml", PACKAGE),
                // Its workspace named by the package.
                ("c/root/Cargo.toml", "[workspace]\n"),
                ("c/root/Cargo.lock", ""),
                (
                    "c/fw/Cargo.toml",
                    "[package]\nname = \"fw\"\nversion = \"0.1.0\"\nworkspace = \"../root\"\n",
                ),
            ],
        );
        assert_eq!(
            watched_in(&dir, &dir.join("a/fw")),
            ["a/.cargo/config.toml", "a/fw/Cargo.toml"]
        );
        assert_eq!(watched_in(&dir, &dir.join("b/fw")), ["b/fw/Cargo.toml"]);
        assert_eq!(
            watched_in(&dir, &dir.join("c/fw")),
            ["c/fw/Cargo.toml", "c/root/Cargo.lock", "c/root/Cargo.toml"]
        );
    }

    #[test]
    fn a_cargo_project_is_watched_as_its_manifests_and_its_sources() {
        let dir = std::env::temp_dir().join(format!("simf-watched-cargo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in [
            "Cargo.toml",
            "Cargo.lock",
            "build.rs",
            "rust-toolchain.toml",
            "memory.x",
            "README.md",
            ".cargo/config.toml",
            ".cargo/notes.txt",
            "src/main.rs",
            "src/bin/echo.rs",
            "src/net/mod.rs",
            "src/notes.txt",
            "target/release/build/out.rs",
            "examples/demo.rs",
        ] {
            let path = dir.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let mut expected: Vec<PathBuf> = [
            ".cargo/config.toml",
            "Cargo.lock",
            "Cargo.toml",
            "build.rs",
            "memory.x",
            "rust-toolchain.toml",
            "src/bin/echo.rs",
            "src/main.rs",
            "src/net/mod.rs",
        ]
        .iter()
        .map(|f| dir.join(f))
        .collect();
        expected.sort();
        // Those under it: a config in a folder above the test's counts too.
        let own = |files: Vec<PathBuf>| -> Vec<PathBuf> {
            files.into_iter().filter(|f| f.starts_with(&dir)).collect()
        };
        assert_eq!(own(watched(&dir)), expected);
        // The old name of the toolchain file counts too.
        std::fs::write(dir.join("rust-toolchain"), "").unwrap();
        assert!(watched(&dir).contains(&dir.join("rust-toolchain")));
        // And the old name of cargo's config file.
        std::fs::write(dir.join(".cargo/config"), "").unwrap();
        assert!(watched(&dir).contains(&dir.join(".cargo/config")));
        assert!(is_cargo(&dir));
        assert!(!is_cargo(&dir.join("src")));
    }
}
