//! Crates for a Cargo project, through cargo: its command lines, and its answers as
//! cargo 1.99 gave them.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use simf_mcu::arduino::{Ran, Runner};
use simf_mcu::cargo::UNSET;
use simf_mcu::crates::{Add, Crates, Feature, FoundCrate};

/// Answers every command the same way, and keeps the lines with their folders.
#[derive(Debug)]
struct Stand {
    success: bool,
    stdout: &'static str,
    stderr: &'static str,
    lines: Mutex<Vec<(PathBuf, String)>>,
}

impl Runner for Stand {
    fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
        panic!("cargo is run in the project's folder");
    }

    fn run_in(
        &self,
        folder: &Path,
        unset: &[&str],
        program: &Path,
        args: &[OsString],
    ) -> std::io::Result<Ran> {
        assert_eq!(unset, UNSET);
        assert_eq!(program, Path::new("cargo-here"));
        let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let line = (folder.to_path_buf(), words.join(" "));
        self.lines.lock().unwrap().push(line);
        Ok(Ran {
            success: self.success,
            stdout: self.stdout.into(),
            stderr: self.stderr.into(),
        })
    }
}

fn crates(success: bool, stdout: &'static str, stderr: &'static str) -> (Crates, Arc<Stand>) {
    let stand = Arc::new(Stand {
        success,
        stdout,
        stderr,
        lines: Mutex::default(),
    });
    let crates = Crates::with("cargo-here".into(), "project".into(), stand.clone());
    (crates, stand)
}

fn line(stand: &Stand) -> String {
    let lines = stand.lines.lock().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0, Path::new("project"));
    lines[0].1.clone()
}

#[test]
fn a_search_gives_names_versions_and_what_each_is() {
    let (c, stand) = crates(
        true,
        "embedded-hal = \"1.0.0\"         # A HAL = \"for\" # embedded systems …\n\
         bare = \"0.1.0-rc.1+b\"\n\
         ... and 2262 crates more (use --limit N to see more)\n",
        "note: to learn more about a package, run `cargo info <name>`\n",
    );
    let one = |name: &str, version: &str, about: &str| FoundCrate {
        name: name.into(),
        version: version.into(),
        about: about.into(),
    };
    assert_eq!(
        c.search("--hal").unwrap(),
        [
            one(
                "embedded-hal",
                "1.0.0",
                "A HAL = \"for\" # embedded systems …"
            ),
            one("bare", "0.1.0-rc.1+b", ""),
        ]
    );
    assert_eq!(line(&stand), "search --color never --limit 50 -- --hal");
    let (c, _) = crates(true, "", "");
    assert!(c.search("zzqqxxyyqq").unwrap().is_empty());
}

#[test]
fn a_crates_description_is_whole_and_its_features_say_which_are_on() {
    let (c, stand) = crates(
        true,
        "serde #serde #no_std\nA generic framework\nin two lines\nversion: 1.0.228 (latest \
         1.0.230)\nlicense: MIT OR Apache-2.0\nfeatures:\n +default      = [std]\n  std          \
         = [serde_core/std]\n +alloc        = []\n  __private    = []\n  rc = []\n\
         dependencies:\n +serde_core@1.0.228\n  odd = [not a feature]\n",
        "    Updating crates.io index\n",
    );
    let info = c.info("serde", "1.0.228").unwrap();
    // Without `--verbose`, cargo only counts the features of a crate that has many
    // (embassy-time 0.5.0: "177 deactivated features").
    assert_eq!(
        line(&stand),
        "info --color never --verbose -- serde@1.0.228"
    );
    assert_eq!(info.about, "A generic framework in two lines");
    assert!(info.has_default);
    let feature = |name: &str, by_default| Feature {
        name: name.into(),
        by_default,
    };
    assert_eq!(
        info.features,
        [
            feature("std", false),
            feature("alloc", true),
            feature("rc", false)
        ]
    );
    // One without a description or features.
    let (c, _) = crates(true, "bare\nversion: 0.1.0\nlicense: MIT\n", "");
    let info = c.info("bare", "0.1.0").unwrap();
    assert_eq!((info.about.as_str(), info.has_default), ("", false));
    assert!(info.features.is_empty());
}

#[test]
fn adding_and_removing_edit_the_projects_manifest() {
    let (c, stand) = crates(true, "", "      Adding heapless v0.9.4 to dependencies\n");
    let mut add = Add {
        name: "heapless".into(),
        version: "0.9.4".into(),
        default_features: true,
        features: Vec::new(),
    };
    c.add(&add).unwrap();
    assert_eq!(line(&stand), "add --color never -- heapless@0.9.4");
    let (c, stand) = crates(true, "", "");
    add.default_features = false;
    add.features = vec!["serde".into(), "ufmt".into()];
    c.add(&add).unwrap();
    assert_eq!(
        line(&stand),
        "add --color never --no-default-features --features serde,ufmt -- heapless@0.9.4"
    );
    let (c, stand) = crates(true, "", "");
    c.remove("heapless").unwrap();
    assert_eq!(line(&stand), "remove --color never -- heapless");
}

#[test]
fn a_refusal_is_said_in_cargos_words_without_its_progress() {
    let (c, _) = crates(
        false,
        "",
        "    Updating crates.io index\n      Adding heapless v0.9.4 to dependencies\nerror: \
         unrecognized feature for crate heapless: nope\n\ndisabled features:\n    alloc\n",
    );
    assert_eq!(
        c.remove("x").unwrap_err().to_string(),
        "unrecognized feature for crate heapless: nope\n\ndisabled features:\n    alloc"
    );
    // Words without `error:` are said whole.
    let (c, _) = crates(false, "", "rustup: no toolchain\n");
    assert_eq!(
        c.search("x").unwrap_err().to_string(),
        "rustup: no toolchain"
    );
}
