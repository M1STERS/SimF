//! How far a build of a program is, for a progress bar: what arduino-cli and cargo take
//! long to do, told while they do it.
//!
//! - **cargo** counts its crates itself, and says so when asked
//!   (`CARGO_TERM_PROGRESS_WHEN`): `Building [===>   ] 190/198: esp-hal`.
//! - **arduino-cli** says nothing with `--format json` until it ends, but its build folder
//!   shows the stage it is in, and how many of the files it found it has compiled
//!   (`Watched`). A stage's share of the whole is an estimate, from the time each took in
//!   builds for the ESP32 and the Uno: the percentage is one too. It never goes back, and
//!   100 % is never told: the build has then ended.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How far a build is.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// What is built: the sketch's or the project's name.
    pub name: String,
    /// How much of it is done, from 0 to less than 1, once that is known.
    pub fraction: Option<f64>,
}

impl Step {
    /// The fraction as a percentage, rounded down.
    pub fn percent(&self) -> Option<u32> {
        self.fraction.map(|f| (f * 100.0) as u32)
    }
}

/// Where a build tells how far it is, and who waits for it reads it: its clones are the
/// same place.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Mutex<Option<Step>>>);

impl Progress {
    /// The build under way now, if there is one.
    pub fn now(&self) -> Option<Step> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, step: Option<Step>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = step;
    }

    /// A build of `source` (a sketch, its folder or a project's folder) begins.
    pub(crate) fn begin(&self, source: &Path) -> Building<'_> {
        let absolute = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
        let sketch = absolute.extension().is_some_and(|e| e == "ino");
        let name = if sketch {
            absolute.file_stem()
        } else {
            absolute.file_name()
        }
        .unwrap_or(absolute.as_os_str());
        self.set(Some(Step {
            name: name.to_string_lossy().into_owned(),
            fraction: None,
        }));
        Building(self)
    }
}

/// A build under way: it is over when this goes.
pub(crate) struct Building<'p>(&'p Progress);

impl Building<'_> {
    /// `fraction` of it is done; less than was told before is not told.
    pub(crate) fn done(&self, fraction: f64) {
        let mut step = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(step) = &mut *step {
            let told = step.fraction.unwrap_or(0.0);
            step.fraction = Some(fraction.clamp(told, 0.99));
        }
    }
}

impl Drop for Building<'_> {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

/// The variables that make cargo count its crates with no terminal to show it on
/// (The Cargo Book, "Configuration", `term.progress`).
pub(crate) const COUNTED: [(&str, &str); 2] = [
    ("CARGO_TERM_PROGRESS_WHEN", "always"),
    ("CARGO_TERM_PROGRESS_WIDTH", "80"),
];

/// The part done that a piece of cargo's progress line tells: `Building [==>  ] 3/198: a, b`.
pub(crate) fn counted(said: &str) -> Option<f64> {
    let (_, rest) = bar(said)?;
    let count = rest.split(':').next()?.trim();
    let (done, all) = count.split_once('/')?;
    let (done, all): (u32, u32) = (done.trim().parse().ok()?, all.trim().parse().ok()?);
    (all > 0 && done <= all).then(|| f64::from(done) / f64::from(all))
}

/// The bar of a piece of cargo's progress line, and what follows it.
fn bar(said: &str) -> Option<(&str, &str)> {
    let rest = said.trim_start().strip_prefix("Building [")?;
    let (bar, rest) = rest.split_once(']')?;
    bar.chars()
        .all(|c| matches!(c, '=' | '>' | ' '))
        .then_some((bar, rest))
}

/// What cargo said on its error output without the progress lines it drew over each other.
pub(crate) fn without_bars(said: &str) -> String {
    said.lines()
        .filter_map(|line| {
            if !line.contains('\r') && bar(line).is_none() {
                return Some(line.to_string());
            }
            let kept: Vec<&str> = line
                .split('\r')
                .filter(|part| bar(part).is_none() && !part.trim().is_empty())
                .collect();
            (!kept.is_empty()).then(|| kept.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The stages of a compile with arduino-cli, as its build folder shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    /// It reads its platforms and libraries.
    Reading,
    /// The sketch is one file (`sketch/*.merged`): the libraries it includes are found.
    Finding,
    /// They are known (`libraries.cache`): the sketch is compiled.
    Sketch,
    /// The sketch is (`sketch/*.o`): the libraries are compiled.
    Libraries,
    /// So is the board's core.
    Core,
    /// The core is one file (`core/core.a`): the program is linked.
    Linking,
    /// It is (`*.elf`): its size and its files for the flash.
    Writing,
}

/// The seconds each stage lasts, for a sketch never built and for one built again. Measured
/// with arduino-cli 1.5.1 and a sketch with a web server for the ESP32 (core 3.3.12), in
/// 106 s and 19 s; the Uno's builds go through the same stages in 10 s.
const FIRST: [f64; 7] = [4.0, 46.0, 5.0, 23.0, 15.0, 8.0, 5.0];
const AGAIN: [f64; 7] = [5.0, 3.0, 5.0, 0.5, 0.5, 1.0, 4.0];

/// The build folder of a compile under way.
pub(crate) struct Watched<'f> {
    folder: &'f Path,
    started: SystemTime,
    /// The seconds of each stage.
    lasts: [f64; 7],
    /// The files the libraries and the core had when it began, if it was built before.
    before: [usize; 2],
    stage: Stage,
    since: Instant,
}

/// What a folder's files show: those that end so and are newer than the compile's start.
struct Seen {
    dependencies: usize,
    objects: usize,
}

impl<'f> Watched<'f> {
    /// `folder`, where a compile is about to start.
    pub(crate) fn new(folder: &'f Path) -> Self {
        let any = SystemTime::UNIX_EPOCH;
        let count = |name| files(&folder.join(name), ".o", any);
        let again = has(folder, ".elf", any);
        Watched {
            folder,
            // (A file system may tell a time a little before the clock's.)
            started: SystemTime::now() - Duration::from_millis(20),
            lasts: if again { AGAIN } else { FIRST },
            before: [count("libraries"), count("core")],
            stage: Stage::Reading,
            since: Instant::now(),
        }
    }

    /// The stage the folder shows.
    fn look(&self) -> Stage {
        let sketch = self.folder.join("sketch");
        let new = |folder: &Path, end| has(folder, end, self.started);
        let core = self.folder.join("core");
        if new(self.folder, ".elf") {
            Stage::Writing
        } else if new(&core, ".a") {
            Stage::Linking
        } else if files(&core, ".o", self.started) > 0 {
            Stage::Core
        } else if new(&sketch, ".o") {
            Stage::Libraries
        } else if new(self.folder, "libraries.cache") {
            Stage::Sketch
        } else if new(&sketch, ".merged") {
            Stage::Finding
        } else {
            Stage::Reading
        }
    }

    /// The files of the folder `name` that are done, of those it had or is known to get.
    fn compiled(&self, name: &str, before: usize) -> Option<f64> {
        let folder = self.folder.join(name);
        let seen = Seen {
            dependencies: files(&folder, ".d", self.started),
            objects: files(&folder, ".o", self.started),
        };
        let all = seen.dependencies.max(before);
        (all > 0).then_some(seen.objects as f64 / all as f64)
    }

    /// The part done at `now`.
    pub(crate) fn done(&mut self, now: Instant) -> f64 {
        let stage = self.look();
        if stage > self.stage {
            self.stage = stage;
            self.since = now;
        }
        let at = self.stage as usize;
        let counted = match self.stage {
            Stage::Libraries => self.compiled("libraries", self.before[0]),
            // The core's files are found as they are compiled: known from the last time only.
            Stage::Core if self.before[1] > 0 => self.compiled("core", self.before[1]),
            _ => None,
        };
        // With nothing to count, the time that has passed says how much, slower and slower.
        let within = counted.unwrap_or_else(|| {
            let passed = now.saturating_duration_since(self.since).as_secs_f64();
            1.0 - (-1.5 * passed / self.lasts[at]).exp()
        });
        let before: f64 = self.lasts[..at].iter().sum();
        let all: f64 = self.lasts.iter().sum();
        (before + within.min(1.0) * self.lasts[at]) / all
    }
}

/// Whether `folder` has a file that ends in `end` and is no older than `since`.
fn has(folder: &Path, end: &str, since: SystemTime) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    entries.flatten().any(|e| matches(&e, end, since))
}

/// How many files under `folder` end in `end` and are no older than `since`.
fn files(folder: &Path, end: &str, since: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(kind) if kind.is_dir() => files(&e.path(), end, since),
            _ => usize::from(matches(&e, end, since)),
        })
        .sum()
}

fn matches(entry: &fs::DirEntry, end: &str, since: SystemTime) -> bool {
    entry.file_name().to_string_lossy().ends_with(end)
        && (since == SystemTime::UNIX_EPOCH
            || entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|m| m >= since))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simf-progress-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(folder: &Path, file: &str) {
        let path = folder.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    #[test]
    fn cargos_own_count_is_read() {
        // As cargo 1.96 writes them with a width of 60.
        assert_eq!(
            counted("    Building [===>     ] 99/198: esp-hal, proc-ma…"),
            Some(0.5)
        );
        assert_eq!(counted("    Building [       ] 0/4"), Some(0.0));
        assert_eq!(counted("   Compiling litrs v1.1.0"), None);
        assert_eq!(counted("    Building [       ] 0/0: a"), None);
        // An error may show such a text of the program's.
        assert_eq!(counted("Building [x] 1/2"), None);
    }

    #[test]
    fn cargos_bars_are_not_among_its_errors() {
        let said = "   Compiling a v1.0.0\r\n    Building [=>  ] 1/3: b\r    Building [==> ] 2/3: c\r\
                    error: no such thing\n --> src/main.rs:2:1\n    Building [==> ] 2/3: c\r\n\
                    error: could not compile";
        assert_eq!(
            without_bars(said),
            "   Compiling a v1.0.0\nerror: no such thing\n --> src/main.rs:2:1\n\
             error: could not compile"
        );
    }

    #[test]
    fn a_first_build_goes_through_its_stages_and_never_back() {
        let folder = scratch("first");
        let mut watched = Watched::new(&folder);
        let start = watched.since;
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        assert_eq!(watched.done(at(0.0)), 0.0);
        let mut last = 0.0;
        let mut next = |watched: &mut Watched, seconds: f64, low: f64, high: f64| {
            let done = watched.done(at(seconds));
            assert!(done >= last, "back from {last} to {done}");
            assert!((low..=high).contains(&done), "{done} at {seconds} s");
            last = done;
        };
        // The marks and the seconds of a real build: its share of 106 s, within 15 %.
        next(&mut watched, 3.0, 0.0, 0.18);
        write(&folder, "sketch/a.ino.cpp.merged");
        for k in 0..4 {
            write(&folder, &format!("libraries/WiFi/{k}.cpp.d"));
        }
        next(&mut watched, 4.0, 0.03, 0.19);
        next(&mut watched, 27.0, 0.15, 0.40);
        write(&folder, "libraries.cache");
        next(&mut watched, 50.0, 0.40, 0.55);
        write(&folder, "sketch/a.ino.cpp.o");
        next(&mut watched, 55.0, 0.45, 0.60);
        write(&folder, "libraries/WiFi/0.cpp.o");
        write(&folder, "libraries/WiFi/1.cpp.o");
        next(&mut watched, 66.0, 0.55, 0.70);
        write(&folder, "libraries/WiFi/2.cpp.o");
        write(&folder, "libraries/WiFi/3.cpp.o");
        next(&mut watched, 77.0, 0.70, 0.80);
        write(&folder, "core/main.cpp.o");
        next(&mut watched, 78.0, 0.70, 0.80);
        write(&folder, "core/core.a");
        next(&mut watched, 92.0, 0.80, 0.95);
        write(&folder, "a.ino.elf");
        next(&mut watched, 101.0, 0.90, 0.99);
        next(&mut watched, 1000.0, 0.90, 1.0);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_build_made_before_is_not_taken_for_this_one() {
        let folder = scratch("again");
        let files = [
            "sketch/a.ino.cpp.merged",
            "sketch/a.ino.cpp.o",
            "libraries.cache",
            "libraries/WiFi/1.cpp.o",
            "core/core.a",
            "core/main.cpp.o",
            "a.ino.elf",
        ];
        for file in files {
            write(&folder, file);
        }
        std::thread::sleep(Duration::from_millis(60));
        let mut watched = Watched::new(&folder);
        let start = watched.since;
        assert_eq!(watched.done(start), 0.0);
        write(&folder, "a.ino.elf");
        // 15 of the 19 seconds are over.
        let done = watched.done(start + Duration::from_secs(15));
        assert!((done - 15.0 / 19.0).abs() < 1e-9, "{done}");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_build_is_told_until_it_is_over() {
        let progress = Progress::default();
        let waits = progress.clone();
        assert_eq!(waits.now(), None);
        let building = progress.begin(Path::new("boards/night_light.ino"));
        let step = waits.now().unwrap();
        assert_eq!((step.name.as_str(), step.percent()), ("night_light", None));
        building.done(0.456);
        assert_eq!(waits.now().unwrap().percent(), Some(45));
        building.done(0.3);
        assert_eq!(waits.now().unwrap().percent(), Some(45));
        building.done(1.0);
        assert_eq!(waits.now().unwrap().percent(), Some(99));
        drop(building);
        assert_eq!(waits.now(), None);
    }
}
