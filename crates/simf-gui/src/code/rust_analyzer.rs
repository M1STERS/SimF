//! `rust-analyzer` for a Cargo project: where it is, and how it is started so that it
//! does not hold up SimF's builds.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde_json::json;
use simf_netlist::arduino::Runner;
use simf_netlist::cargo::{UNSET, environment};

use super::lsp::{Link, Reads, Setup, uri};

/// The variable that names rust-analyzer.
const VARIABLE: &str = "SIMF_RUST_ANALYZER";

/// Finds the rust-analyzer for the project in `folder`: `SIMF_RUST_ANALYZER`, read through
/// `var`, else the one of the project's own toolchain, which `runner` asks rustup for
/// (`cargo` is beside it). Else what to do about it.
pub fn find(
    var: impl Fn(&str) -> Option<OsString>,
    folder: &Path,
    cargo: &Path,
    runner: &dyn Runner,
) -> Result<PathBuf, String> {
    if let Some(given) = var(VARIABLE).filter(|v| !v.is_empty()) {
        let given = PathBuf::from(given);
        return if given.is_file() {
            Ok(given)
        } else {
            Err(format!(
                "{VARIABLE} names `{}`, which does not exist",
                given.display()
            ))
        };
    }
    let rustup = cargo.with_file_name(if cfg!(windows) {
        "rustup.exe"
    } else {
        "rustup"
    });
    let args = ["which", "rust-analyzer"].map(OsString::from);
    let ran = runner.run_in(folder, UNSET, &rustup, &args).map_err(|e| {
        format!(
            "rust-analyzer was not found: `{}` does not run ({e}). Name a rust-analyzer in \
             the variable {VARIABLE}",
            rustup.display()
        )
    })?;
    let found = PathBuf::from(String::from_utf8_lossy(&ran.stdout).trim());
    if ran.success && found.is_file() {
        return Ok(found);
    }
    let said = String::from_utf8_lossy(&ran.stderr);
    // Another trouble than the component's: the toolchain itself may be missing.
    if !ran.success && !said.contains("unknown binary") {
        return Err(format!(
            "rust-analyzer was not found. rustup says: {}",
            said.trim()
        ));
    }
    Err(format!(
        "rust-analyzer is not installed for this project's Rust: run `rustup component add \
         rust-analyzer` in `{}`, then start completion again",
        folder.display()
    ))
}

/// How the rust-analyzer at `program` is started for the project in `folder`.
pub fn setup(program: PathBuf, folder: &Path) -> Setup {
    let project = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let root = uri(&project);
    Setup {
        name: "rust-analyzer".into(),
        start: Arc::new(move || {
            let mut command = Command::new(&program);
            command.current_dir(&project);
            for name in UNSET {
                command.env_remove(name);
            }
            command.envs(environment(&program));
            Link::start(command)
        }),
        root: Some(root),
        options: json!({
            // A build of its own at each save would hold up SimF's, and their folder.
            "checkOnSave": false,
            "cargo": {"targetDir": true, "allTargets": false},
            "cachePriming": {"enable": false},
            // It writes a name and a call's brackets; what needs more is left out
            // (`lsp::items`).
            "completion": {
                "postfix": {"enable": false},
                "autoimport": {"enable": false},
                "callable": {"snippets": "add_parentheses"},
            },
        }),
        reads: Reads::TheProject,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use simf_netlist::arduino::Ran;

    use super::*;

    #[derive(Debug)]
    struct Rustup {
        says: Option<String>,
        /// What it says is wrong; `None` when there is no rustup.
        wrong: Option<&'static str>,
        ran: Mutex<Vec<String>>,
    }

    impl Runner for Rustup {
        fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
            panic!("rustup is asked in the project's folder");
        }

        fn run_in(
            &self,
            folder: &Path,
            unset: &[&str],
            program: &Path,
            args: &[OsString],
        ) -> std::io::Result<Ran> {
            assert_eq!(unset, UNSET);
            let name = program.file_stem().unwrap().to_string_lossy();
            let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
            let line = format!("{} {name} {}", folder.display(), words.join(" "));
            self.ran.lock().unwrap().push(line);
            let Some(wrong) = self.wrong else {
                return Err(std::io::ErrorKind::NotFound.into());
            };
            Ok(Ran {
                success: self.says.is_some(),
                stdout: self.says.clone().unwrap_or_default().into_bytes(),
                stderr: wrong.into(),
            })
        }
    }

    #[test]
    fn it_is_the_one_given_or_that_of_the_projects_toolchain() {
        // Any file that is there.
        let there = std::env::current_exe().unwrap();
        const MISSING: &str = "error: unknown binary 'rust-analyzer' in toolchain '1.99.1'\n";
        let rustup = |says: Option<String>| Rustup {
            says,
            wrong: Some(MISSING),
            ran: Mutex::default(),
        };
        let folder = Path::new("project");
        let find = |given: Option<PathBuf>, rustup: &Rustup| {
            let var = |name: &str| {
                let given = given.clone().filter(|_| name == VARIABLE);
                given.map(PathBuf::into_os_string)
            };
            find(var, folder, Path::new("bin/cargo.exe"), rustup)
        };
        let has = rustup(Some(format!("{}\r\n", there.display())));
        assert_eq!(find(Some(there.clone()), &has), Ok(there.clone()));
        assert!(has.ran.lock().unwrap().is_empty());
        let e = find(Some("not-there".into()), &has).unwrap_err();
        assert!(e.contains("`not-there`, which does not exist"), "{e}");
        assert_eq!(find(None, &has), Ok(there));
        let ran = has.ran.lock().unwrap().clone();
        assert_eq!(ran, ["project rustup which rust-analyzer"]);
        for says in [None, Some("not-there".to_string())] {
            let e = find(None, &rustup(says)).unwrap_err();
            assert!(e.contains("`rustup component add rust-analyzer`"), "{e}");
        }
        // Another trouble has other advice: rustup's own, or none of it.
        let mut other = rustup(None);
        other.wrong = Some(
            "error: toolchain '1.2.3' is not installed\nhelp: run `rustup toolchain install`\n",
        );
        let e = find(None, &other).unwrap_err();
        assert!(e.contains("run `rustup toolchain install`"), "{e}");
        assert!(!e.contains("component"), "{e}");
        other.wrong = None;
        let e = find(None, &other).unwrap_err();
        assert!(e.contains("SIMF_RUST_ANALYZER"), "{e}");
        assert!(!e.contains("component"), "{e}");
    }

    #[test]
    fn it_holds_no_build_up_and_writes_names_and_parentheses() {
        let setup = setup("rust-analyzer".into(), Path::new("project"));
        let options = &setup.options;
        assert_eq!(options["checkOnSave"], false);
        assert_eq!(options["cargo"]["targetDir"], true);
        assert_eq!(options["completion"]["autoimport"]["enable"], false);
        assert_eq!(options["completion"]["postfix"]["enable"], false);
        assert_eq!(
            options["completion"]["callable"]["snippets"],
            "add_parentheses"
        );
        // A project given from where SimF was started has its whole path.
        let folder = std::path::absolute("project").unwrap();
        assert_eq!(setup.root, Some(uri(&folder)));
    }
}
