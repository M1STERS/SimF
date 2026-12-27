//! `simf build` with an ESP32-C3: a Cargo project given directly, and a netlist whose
//! chip runs an ELF or a project's program. The programs are the test firmware's
//! (`tests/firmware/esp32c3`); each test says it was skipped when its Rust target
//! is not installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use simf_netlist::cargo::{self, BuildError, Builder};

fn project() -> PathBuf {
    std::path::absolute(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/firmware/esp32c3"))
        .unwrap()
}

/// The test firmware's programs, or `None` (after a message) without the target.
fn built(test: &str) -> Option<Vec<cargo::Program>> {
    let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
    match Builder::new(program).build(&project()) {
        Ok(programs) => Some(programs),
        Err(BuildError::MissingTarget { target }) => {
            eprintln!("skipped {test}: the Rust target {target} is not installed");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-cli-c3-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn simf(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simf"))
        // Never the models of whoever runs the tests.
        .env(
            "SIMF_MODELS_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/no-models"),
        )
        .args(args)
        .current_dir(dir)
        .output()
        .expect("simf runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// An `X` line for a C3 with every GPIO on its own node, EN and VDD on `vdd`.
fn chip(parameters: &str) -> String {
    let gpio: Vec<String> = (0..22).map(|k| format!("gpio{k}")).collect();
    format!("X1 {} vdd vdd 0 esp32c3 {parameters}\n", gpio.join(" "))
}

#[test]
fn build_of_a_cargo_project_lists_its_programs() {
    let Some(programs) = built("project") else {
        return;
    };
    let dir = folder("project");
    let out = simf(&dir, &["build", &project().display().to_string()]);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    for p in &programs {
        assert!(
            stdout.contains(&format!("built `{}`: {}", p.name, p.elf.display())),
            "{stdout}"
        );
    }
    // -o and --board are arduino-cli's.
    let out = simf(
        &dir,
        &["build", &project().display().to_string(), "-o", "x.elf"],
    );
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("cargo writes"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn build_of_a_netlist_says_what_each_c3_runs() {
    let Some(programs) = built("netlist") else {
        return;
    };
    let dir = folder("netlist");
    let hello = &programs.iter().find(|p| p.name == "hello").unwrap().elf;
    std::fs::copy(hello, dir.join("hello.elf")).unwrap();
    let project = project().display().to_string();
    let netlist = format!(
        "* two C3s\n{}{}V1 vdd 0 3.3\n.tran 0 1m\n.end\n",
        chip("firmware=hello.elf"),
        chip(&format!("firmware=\"{project}\" bin=blinky")).replace("X1", "X2")
    );
    std::fs::write(dir.join("main.cir"), netlist).unwrap();
    let out = simf(&dir, &["build", "main.cir"]);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        stdout.contains("X1:chip runs `hello.elf`, which needs no build"),
        "{stdout}"
    );
    assert!(
        stdout.contains("X2:chip runs `") && stdout.contains("the program `blinky` of `"),
        "{stdout}"
    );
}
