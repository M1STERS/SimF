//! Rebuild on save: the window looks at the modification times of the schematic's
//! firmware once a second (no file-watching crate: the standard library is enough).
//! A change during a live run stops it and starts it again from 0 s, as an upload
//! resets the board; while nothing runs, source code is built in the background and the
//! build only reports.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

use simf_netlist::arduino::{Compiler, Settings, is_source};
use simf_schematic::{Catalog, ItemId, PartKind, Schematic};

use super::SimfApp;
use crate::runner::{RunProblem, listed};

/// How often the files are looked at.
pub(super) const EVERY: Duration = Duration::from_secs(1);

/// The kinds of file a sketch is made of: a change to any of them beside the source
/// changes the build.
const SKETCH_FILES: [&str; 6] = ["ino", "cpp", "c", "h", "hpp", "s"];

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

/// The files whose changes change what `path` builds: a sketch folder's sketch files;
/// a source file and the sketch files beside it; any other file itself.
fn watched(path: &Path) -> Vec<PathBuf> {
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

/// The modification times seen so far.
#[derive(Debug, Default)]
pub(super) struct Watch {
    stamps: HashMap<PathBuf, Option<SystemTime>>,
    /// When the files were last looked at.
    pub(super) last: Option<Instant>,
    /// A background build going on: its report.
    build: Option<Receiver<Report>>,
}

impl Watch {
    /// The files of `files` whose modification time changed since they were last
    /// looked at (a file seen for the first time has not changed; one that appears or
    /// disappears has).
    pub(super) fn changed<'a>(
        &mut self,
        files: impl IntoIterator<Item = &'a Path>,
    ) -> Vec<PathBuf> {
        let mut changed = Vec::new();
        for file in files {
            let stamp = std::fs::metadata(file).and_then(|m| m.modified()).ok();
            match self.stamps.insert(file.to_path_buf(), stamp) {
                Some(before) if before != stamp => changed.push(file.to_path_buf()),
                _ => {}
            }
        }
        changed
    }
}

/// What a background build found.
#[derive(Debug)]
enum Report {
    Built(String),
    Failed { part: ItemId, message: String },
}

impl SimfApp {
    /// Looks at the schematic's firmware files now (the window does it once a
    /// second): a change restarts a live run, or builds the source in the background
    /// while nothing runs.
    pub fn check_firmware(&mut self) {
        self.watch.last = Some(Instant::now());
        if self.text.is_some() || self.waves_only {
            return;
        }
        let folder = self.document.folder();
        let firmware = firmware_files(self.document.schematic(), &self.catalog, &folder);
        let changed = self.watch.changed(
            firmware
                .iter()
                .flat_map(|f| f.files.iter().map(PathBuf::as_path)),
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
            self.play();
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
            .filter(|f| is_source(&f.path) && f.files.iter().any(|p| changed.contains(p)))
            .collect();
        if sources.is_empty() {
            self.status = Some(format!("{name} changed: the next run loads it"));
            return;
        }
        let (send, receive) = channel();
        std::thread::spawn(move || {
            let compiler = match Compiler::new(&Settings::default()) {
                Ok(c) => c,
                Err(e) => {
                    let _ = send.send(Report::Failed {
                        part: sources[0].part,
                        message: e.to_string(),
                    });
                    return;
                }
            };
            for f in sources {
                let report = match compiler.compile(&f.path, &f.board) {
                    Ok(build) => Report::Built(format!("{}: built, {}", f.name, build.summary())),
                    Err(e) => Report::Failed {
                        part: f.part,
                        message: format!("part `{}`: {e}", f.name),
                    },
                };
                if send.send(report).is_err() {
                    return;
                }
            }
        });
        self.watch.build = Some(receive);
        // The last build's errors go: this build lists its own.
        self.problems.clear();
        self.problems_revision = None;
        self.status = Some(format!("{name} changed: building…"));
    }

    /// Takes the background build's reports; looks at the files when they are due.
    pub(super) fn poll_firmware(&mut self) {
        if let Some(receive) = &self.watch.build {
            loop {
                match receive.try_recv() {
                    Ok(Report::Built(summary)) => self.status = Some(summary),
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
        if self.watch.last.is_none_or(|t| t.elapsed() >= EVERY) {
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
        assert!(watch.changed([file.as_path()]).is_empty(), "first look");
        assert!(watch.changed([file.as_path()]).is_empty(), "unchanged");
        let later = SystemTime::now() + Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(watch.changed([file.as_path()]), std::slice::from_ref(&file));
        assert!(watch.changed([file.as_path()]).is_empty());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            watch.changed([file.as_path()]),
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
}
