//! `simf models`, with a models folder of the test's own.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A working folder and a models folder, neither with anything in it; the second is not
/// even there.
fn folders(test: &str) -> (PathBuf, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("models")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    (work, dir.join("models"))
}

fn simf(work: &Path, models: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
        .current_dir(work)
        .env("SIMF_MODELS_DIR", models)
        .args(args)
        .output()
        .unwrap()
}

fn ok(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn error(out: &Output) -> String {
    assert!(!out.status.success());
    String::from_utf8_lossy(&out.stderr).into_owned()
}

const TWO: &str = "* two\n.subckt HALF in out\nR1 in out 1k\nR2 out 0 1k\n.ends\n.subckt OTHER a b\nR1 a b 1k\n.ends\n";

#[test]
fn an_added_model_runs_from_any_folder() {
    let (work, models) = folders("runs");
    std::fs::write(work.join("two.lib"), TWO).unwrap();
    let e = error(&simf(&work, &models, &["models", "add", "two.lib"]));
    assert!(e.contains("choose one with `--subcircuit`"), "{e}");
    assert!(e.contains("HALF (in out) in `two.lib`"), "{e}");
    assert!(!models.exists());
    let e = error(&simf(
        &work,
        &models,
        &["models", "add", "two.lib", "--subcircuit", "third"],
    ));
    assert!(e.contains("there is no subcircuit `third`"), "{e}");

    let said = ok(&simf(
        &work,
        &models,
        &["models", "add", "two.lib", "--subcircuit", "half"],
    ));
    assert!(said.contains("Use it as `half`"), "{said}");
    std::fs::remove_file(work.join("two.lib")).unwrap();
    std::fs::write(work.join("c.cir"), "t\nV1 a 0 4\nX1 a b half\n.op\n").unwrap();
    let out = ok(&simf(&work, &models, &["run", "c.cir"]));
    let line = out.lines().find(|l| l.contains("V(b)")).unwrap();
    assert!(line.contains('2'), "{line}");
    let list = ok(&simf(&work, &models, &["components"]));
    assert!(list.contains("HALF of two.lib"), "{list}");

    // Another file of the same name.
    std::fs::write(work.join("two.lib"), TWO.replace("1k", "2k")).unwrap();
    let add = [
        "models",
        "add",
        "two.lib",
        "--subcircuit",
        "half",
        "--replace",
    ];
    let e = error(&simf(&work, &models, &add[..5]));
    assert!(e.contains("`--replace` replaces it"), "{e}");
    ok(&simf(&work, &models, &add));
    let again = ok(&simf(&work, &models, &add[..5]));
    assert!(again.contains("It was already added."), "{again}");
}

#[test]
fn a_known_model_is_added_for_simfs_own_component() {
    let (work, models) = folders("known");
    let list = ok(&simf(&work, &models, &["models"]));
    for needle in [
        "ua741: UA741.301",
        "https://www.ti.com/product/UA741",
        "Texas Instruments",
        "non-commercial",
    ] {
        assert!(list.contains(needle), "{needle}: {list}");
    }
    std::fs::write(
        work.join("c.cir"),
        "t\nVCC p 0 15\nVEE n 0 -15\nV1 a 0 1\nX1 a o p n o ua741\n.op\n",
    )
    .unwrap();
    let e = error(&simf(&work, &models, &["run", "c.cir"]));
    assert!(e.contains("cannot find the model file `UA741.301`"), "{e}");
    assert!(
        e.contains(&*models.join("UA741.301").to_string_lossy()),
        "{e}"
    );
    assert!(e.contains("simf models"), "{e}");

    // A stand-in of ours, so another version than the tested one.
    std::fs::write(
        work.join("UA741.301"),
        ".subckt UA741 1 2 3 4 5\nE1 5 0 1 2 1e6\nR1 1 2 1meg\nR2 3 4 1meg\n.ends\n",
    )
    .unwrap();
    let e = error(&simf(&work, &models, &["models", "add", "UA741.301"]));
    assert!(e.contains("another version"), "{e}");
    for option in [["--name", "mine"], ["--subcircuit", "UA741"]] {
        let add = ["models", "add", "UA741.301", option[0], option[1]];
        let e = error(&simf(&work, &models, &add));
        assert!(e.contains("another version"), "{option:?}: {e}");
    }
    assert!(!models.exists());
    ok(&simf(
        &work,
        &models,
        &["models", "add", "UA741.301", "--other-version"],
    ));
    std::fs::remove_file(work.join("UA741.301")).unwrap();
    ok(&simf(&work, &models, &["run", "c.cir"]));
    let list = ok(&simf(&work, &models, &["models"]));
    let path = models.join("UA741.301").display().to_string();
    assert!(list.contains(&format!("added:  {path}")), "{list}");
    assert!(!list.contains("https://www.ti.com/product/UA741"), "{list}");
}

/// What is beside the circuit, or in a `--lib` folder, wins over the models folder.
#[test]
fn the_models_folder_is_looked_in_last() {
    let (work, models) = folders("last");
    let library = work.join("lib");
    for (folder, ohms) in [(&work, "1k"), (&library, "2k"), (&models, "4k")] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(
            folder.join("r.lib"),
            format!(".subckt R a\nR1 a 0 {ohms}\n.ends\n"),
        )
        .unwrap();
    }
    std::fs::write(work.join("c.cir"), "t\nV1 a 0 4\nX1 a r\n.lib r.lib\n.op\n").unwrap();
    let current = || {
        let out = ok(&simf(&work, &models, &["run", "c.cir", "--lib", "lib"]));
        let line = out.lines().find(|l| l.contains("I(X1:R1)")).unwrap();
        line.to_string()
    };
    for (folder, amps) in [(&work, "4"), (&library, "2"), (&models, "1")] {
        let line = current();
        let number = line
            .split_whitespace()
            .find(|w| w.starts_with(|c: char| c.is_ascii_digit()));
        assert!(number.unwrap().starts_with(amps), "{line}");
        std::fs::remove_file(folder.join("r.lib")).unwrap();
    }
}
