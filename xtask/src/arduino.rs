//! `regen-arduino` and `test-arduino`: arduino-cli in the Docker image of
//! `tools/arduino`, to record the outputs that the tests without arduino-cli parse, and
//! to run the tests that need it.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::host_path;

/// The tag of the image built from `tools/arduino/Dockerfile`.
const IMAGE: &str = "simf-arduino-tools";

/// Where the recorded outputs and their sketches are, from the workspace's root.
const RECORDED: &str = "crates/simf-mcu/tests/arduino";

/// The build properties a recorded compile keeps: those SimF reads, and the board's
/// FQBN, the build folder and the core's version, to read the record by. The others
/// are the core's `platform.txt` and `boards.txt`, expanded, which are not ours to copy.
const KEPT: [&str; 8] = [
    "build.f_cpu",
    "build.fqbn",
    "build.mcu",
    "build.path",
    "build.project_name",
    "compiler.path",
    "name",
    "version",
];

/// Fails unless Docker runs, then builds the image.
fn build_image(root: &Path) -> Result<()> {
    let running = Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !running {
        bail!("Docker is not running (or not installed): start Docker Desktop and try again");
    }
    let status = Command::new("docker")
        .args([
            "build",
            "-t",
            IMAGE,
            &host_path(&root.join("tools/arduino"))?,
        ])
        .status()
        .context("running docker build")?;
    if !status.success() {
        bail!("`docker build` of tools/arduino failed ({status})");
    }
    Ok(())
}

/// Whether a build property is one a recorded compile keeps.
fn kept(property: &str) -> bool {
    let key = property.split_once('=').map_or(property, |(k, _)| k);
    KEPT.contains(&key) || key.starts_with("runtime.tools.") && key.ends_with(".path")
}

/// `output` with only the build properties it keeps (see [`KEPT`]).
fn trimmed(mut output: Value) -> Value {
    if let Some(Value::Array(properties)) = output.pointer_mut("/builder_result/build_properties") {
        properties.retain(|p| p.as_str().is_some_and(kept));
    }
    output
}

/// `cargo xtask regen-arduino`: runs arduino-cli in the image on our sketches and
/// stores its outputs (JSON) next to them.
pub fn regen(root: &Path) -> Result<bool> {
    build_image(root)?;
    let dir = root.join(RECORDED);
    let sketches = format!("{}:/sketches:ro", host_path(&dir.join("sketches"))?);
    let compile = |fqbn: &'static str, sketch: &'static str| {
        vec![
            "compile",
            "--fqbn",
            fqbn,
            "--build-path",
            "/tmp/build",
            "--format",
            "json",
            sketch,
        ]
    };
    let records: [(&str, Vec<&str>); 4] = [
        ("version", vec!["version", "--format", "json"]),
        ("compile-ok", compile("arduino:avr:uno", "/sketches/blink")),
        (
            "compile-error",
            compile("arduino:avr:uno", "/sketches/broken"),
        ),
        // A platform the image does not have.
        (
            "platform-missing",
            compile("arduino:megaavr:uno2018", "/sketches/blink"),
        ),
    ];
    for (name, args) in records {
        let output = Command::new("docker")
            .args(["run", "--rm", "-v", &sketches, IMAGE, "arduino-cli"])
            .args(&args)
            .output()
            .context("running docker run")?;
        // A failed compile is what some records are: its output is still JSON.
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value: Value = serde_json::from_str(&stdout).with_context(|| {
            format!(
                "`arduino-cli {}` gave no JSON ({}): {}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
        })?;
        let text = serde_json::to_string_pretty(&trimmed(value))? + "\n";
        let file = dir.join(format!("{name}.json"));
        fs::write(&file, text).with_context(|| format!("writing {}", file.display()))?;
        println!("recorded {RECORDED}/{name}.json");
    }
    Ok(true)
}

/// `cargo xtask test-arduino`: runs the tests that need arduino-cli in the image, with
/// the repository read-only and Cargo's target folder and registry in volumes, so that
/// a second run builds little. A test that does not find arduino-cli fails there
/// instead of being skipped.
pub fn test(root: &Path) -> Result<bool> {
    build_image(root)?;
    let source = format!("{}:/src:ro", host_path(root)?);
    let status = Command::new("docker")
        .args([
            "run",
            "--rm",
            "-v",
            &source,
            "-v",
            "simf-arduino-target:/target",
            "-v",
            "simf-arduino-cargo:/usr/local/cargo/registry",
            "-e",
            "CARGO_TARGET_DIR=/target",
            "-e",
            "SIMF_REQUIRE_ARDUINO_CLI=1",
            "-w",
            "/src",
            IMAGE,
            "cargo",
            "test",
            "--locked",
            "-p",
            "simf-mcu",
            "-p",
            "simf-netlist",
            "-p",
            "simf-cli",
            "--test",
            "arduino",
            "--test",
            "sketches",
        ])
        .status()
        .context("running docker run")?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recorded_compile_keeps_only_the_properties_simf_reads() {
        let output = serde_json::json!({
            "builder_result": {
                "build_properties": [
                    "build.f_cpu=16000000L",
                    "recipe.c.o.pattern=\"{compiler.path}{compiler.c.cmd}\"",
                    "runtime.tools.avr-gcc-7.3.0-atmel3.6.1-arduino7.path=/root/x",
                    "runtime.tools.avr-gcc.path=/root/x",
                    "runtime.platform.path=/root/y",
                    "version=1.8.8",
                ]
            },
            "success": true
        });
        let kept = trimmed(output);
        assert_eq!(
            kept["builder_result"]["build_properties"],
            serde_json::json!([
                "build.f_cpu=16000000L",
                "runtime.tools.avr-gcc-7.3.0-atmel3.6.1-arduino7.path=/root/x",
                "runtime.tools.avr-gcc.path=/root/x",
                "version=1.8.8",
            ])
        );
        assert_eq!(kept["success"], serde_json::json!(true));
    }
}
