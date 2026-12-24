//! `cargo xtask check`: everything a change must pass before it is committed, for people
//! and for AI agents (see `AGENTS.md`).
//!
//! It looks at the change first, without building it: secrets, vendor and compiled files,
//! very large files, tests switched off. If the change touches what a build executes, it
//! stops there until a person has read those files (`--reviewed`), because building runs
//! them. It protects against a mistake of one's own, not against a hostile branch: cargo
//! has already read the manifests, and built and run this very program, before the look
//! starts. Then come the formatter, the linter, the tests, the documentation and the oldest
//! supported Rust versions. Nothing here edits a tracked file, commits or pushes; the logs
//! go to `target/check/`.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Files above this size need a reason to be in the repository.
const LARGE: u64 = 1024 * 1024;

/// Extensions of compiled programs and libraries, which are not tracked.
const COMPILED: &[&str] = &[
    "hex", "elf", "bin", "exe", "dll", "so", "dylib", "a", "o", "rlib", "pdb", "uf2",
];

/// The exception: our own test programs, assembled from the `.S` files beside them.
const ASSEMBLED: &str = "crates/simf-netlist/tests/avr/";

/// Beginnings of well-known tokens and keys (split, so that this file has none).
const SECRETS: &[&str] = &[
    concat!("-----BEGIN ", "PRIVATE KEY"),
    concat!("-----BEGIN RSA ", "PRIVATE KEY"),
    concat!("-----BEGIN EC ", "PRIVATE KEY"),
    concat!("-----BEGIN OPENSSH ", "PRIVATE KEY"),
    concat!("gh", "p_"),
    concat!("gh", "o_"),
    concat!("github", "_pat_"),
    concat!("sk-", "ant-"),
    concat!("AK", "IA"),
    concat!("xox", "b-"),
];

/// What the look at the change found.
#[derive(Debug, Default, PartialEq)]
pub struct Findings {
    /// The change cannot be committed as it is.
    pub refused: Vec<String>,
    /// Building the change runs these: a person reads them first.
    pub runs: Vec<String>,
    /// A person should look at these; the checks go on.
    pub look: Vec<String>,
}

/// What one path of the change means, whatever its content. `path` uses `/`.
pub fn look_at_path(path: &str, deleted: bool, findings: &mut Findings) {
    let name = path.rsplit('/').next().unwrap_or(path);
    // Under src/, a build.rs is a module like any other.
    let builds = (name == "build.rs" && !path.contains("src/"))
        || matches!(
            name,
            "Cargo.toml" | "Cargo.lock" | "rust-toolchain" | "rust-toolchain.toml"
        )
        || path.starts_with(".cargo/")
        || path.contains("/.cargo/");
    if builds {
        findings.runs.push(path.to_string());
    } else if [".github/", ".claude/", "xtask/", "tools/"]
        .iter()
        .any(|folder| path.starts_with(folder))
        || matches!(path, "AGENTS.md" | "CLAUDE.md" | "LICENSE" | ".gitignore")
    {
        findings
            .look
            .push(format!("{path}: decides what runs or what is checked"));
    }
    if deleted {
        if path.contains("tests/") {
            findings
                .look
                .push(format!("{path}: a test file is deleted"));
        }
        return;
    }
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    let compiled = COMPILED.contains(&extension.to_ascii_lowercase().as_str());
    if compiled && !(path.starts_with(ASSEMBLED) && extension == "hex") {
        findings
            .refused
            .push(format!("{path}: compiled files are not tracked"));
    }
    if path.starts_with("library/third-party/") && name != "README.md" {
        findings
            .refused
            .push(format!("{path}: vendor models are not tracked"));
    }
    let env_file = name == ".env" || (name.starts_with(".env.") && name != ".env.example");
    if env_file || matches!(extension, "pem" | "key" | "p12" | "pfx") {
        findings
            .refused
            .push(format!("{path}: looks like a file of secrets"));
    }
}

/// What a line that the change adds means. The line itself is never printed: it may hold
/// a secret.
pub fn look_at_line(path: &str, line: usize, text: &str, findings: &mut Findings) {
    if SECRETS.iter().any(|s| text.contains(s)) {
        findings
            .refused
            .push(format!("{path}:{line}: looks like a key or a token"));
    }
    if path.ends_with(".rs") {
        let code = text.trim_start();
        if code.starts_with("#[ignore") {
            findings
                .look
                .push(format!("{path}:{line}: a test is switched off"));
        }
        if code.starts_with("#[allow(") || code.starts_with("#![allow(") {
            findings
                .look
                .push(format!("{path}:{line}: a lint is silenced"));
        }
    }
}

/// Reads a `git diff --unified=0`: every added line with its file and number.
pub fn look_at_diff(diff: &str, findings: &mut Findings) {
    let (mut path, mut line) = (String::new(), 0usize);
    // Lines left of the current hunk: inside it, `+++` is a line that begins with `++`.
    let (mut removed, mut added) = (0usize, 0usize);
    for text in diff.lines() {
        if removed > 0 && text.starts_with('-') {
            removed -= 1;
        } else if added > 0 && text.starts_with('+') {
            look_at_line(&path, line, &text[1..], findings);
            line += 1;
            added -= 1;
        } else if let Some(name) = text.strip_prefix("+++ b/") {
            path = name.trim_end_matches('\t').to_string();
        } else if let Some(hunk) = text.strip_prefix("@@ -") {
            let mut ranges = hunk.split(' ');
            removed = range(ranges.next()).1;
            (line, added) = range(ranges.next().map(|r| r.trim_start_matches('+')));
        }
    }
}

/// The start and the length of a hunk's range, `12,3` or `12`.
fn range(text: Option<&str>) -> (usize, usize) {
    let text = text.unwrap_or("");
    let (start, length) = text.split_once(',').unwrap_or((text, "1"));
    (start.parse().unwrap_or(0), length.parse().unwrap_or(0))
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .context("running git")?;
    if !output.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Looks at everything that differs from `base`: committed, staged, unstaged, untracked.
fn look(root: &Path, base: &str) -> Result<Findings> {
    let mut findings = Findings::default();
    // -z: names as they are, one after the other. --no-renames: a move is a deletion and
    // an addition.
    let names = git(
        root,
        &["diff", "--no-renames", "--name-status", "-z", base, "--"],
    )?;
    let mut fields = names.split('\0').filter(|f| !f.is_empty());
    let mut present = Vec::new();
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        look_at_path(path, status == "D", &mut findings);
        if status != "D" {
            present.push(path.to_string());
        }
    }
    let diff = git(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--unified=0",
            base,
            "--",
        ],
    )?;
    look_at_diff(&diff, &mut findings);
    let untracked = git(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    for path in untracked.split('\0').filter(|p| !p.is_empty()) {
        look_at_path(path, false, &mut findings);
        if let Ok(text) = fs::read_to_string(root.join(path)) {
            for (k, line) in text.lines().enumerate() {
                look_at_line(path, k + 1, line, &mut findings);
            }
        }
        present.push(path.to_string());
    }
    for path in present {
        let size = fs::metadata(root.join(&path)).map_or(0, |m| m.len());
        if size > LARGE {
            findings
                .refused
                .push(format!("{path}: {} KiB, over 1 MiB", size / 1024));
        }
    }
    Ok(findings)
}

/// Whether a program is here and answers.
fn runs(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The ESP32-C3's test programs: projects of their own, outside the workspace.
const FIRMWARE: [&str; 2] = ["tests/firmware/esp32c3", "tests/firmware/esp32c3-wifi"];

/// Whether the Rust version of the test programs in `project` is installed with its target.
fn esp32c3_target(root: &Path, project: &str) -> bool {
    let file = root.join(project).join("rust-toolchain.toml");
    let text = fs::read_to_string(file).unwrap_or_default();
    let Some(channel) = text
        .lines()
        .find_map(|l| l.strip_prefix("channel = "))
        .map(|c| c.trim().trim_matches('"'))
    else {
        return false;
    };
    Command::new("rustup")
        .args(["target", "list", "--installed", "--toolchain", channel])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("riscv32imc-unknown-none-elf")
        })
}

/// Runs one command of the checks, its output in a log: true when it passed.
fn step(
    root: &Path,
    name: &str,
    program: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> Result<bool> {
    let logs = root.join("target/check");
    fs::create_dir_all(&logs)?;
    let path = logs.join(format!("{name}.log"));
    let log = fs::File::create(&path).with_context(|| format!("writing {}", path.display()))?;
    println!("  {name} ...");
    let passed = Command::new(program)
        .current_dir(root)
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .status()
        .with_context(|| format!("running {program}"))?
        .success();
    if passed {
        println!("  {name}: passed");
    } else {
        println!("  {name}: FAILED (target/check/{name}.log)");
        let text = fs::read(&path).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().collect();
        for line in &lines[lines.len().saturating_sub(15)..] {
            println!("      {line}");
        }
    }
    Ok(passed)
}

struct Options {
    quick: bool,
    reviewed: bool,
    base: Option<String>,
}

fn options(args: &[String]) -> Result<Options> {
    let mut options = Options {
        quick: false,
        reviewed: false,
        base: None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--quick" => options.quick = true,
            "--reviewed" => options.reviewed = true,
            "--base" => {
                let base = args.next().context("--base needs a branch or a commit")?;
                if base.starts_with('-') {
                    bail!("--base needs a branch or a commit, not `{base}`");
                }
                options.base = Some(base.clone());
            }
            other => bail!("unknown option `{other}`: --quick, --reviewed or --base <ref>"),
        }
    }
    Ok(options)
}

/// Runs the checks: true when all of them passed.
pub fn run(root: &Path, args: &[String]) -> Result<bool> {
    let options = options(args)?;
    // What differs from the published main branch, or from the last commit without one.
    let asked = options.base.as_deref().unwrap_or("origin/main");
    let base = match git(root, &["merge-base", asked, "HEAD"]) {
        Ok(base) => base.trim().to_string(),
        Err(e) if options.base.is_some() => return Err(e),
        Err(_) => "HEAD".to_string(),
    };
    println!("The change since {}:", &base[..base.len().min(7)]);
    let findings = look(root, &base)?;
    for (what, list) in [
        ("REFUSED", &findings.refused),
        ("RUNS WHEN BUILT", &findings.runs),
        ("LOOK AT", &findings.look),
    ] {
        for item in list {
            println!("  {what}: {item}");
        }
    }
    if !findings.refused.is_empty() {
        println!(
            "\nFAILED: the change holds what must not be committed. The checks did not start."
        );
        return Ok(false);
    }
    if !findings.runs.is_empty() && !options.reviewed {
        println!(
            "\nSTOPPED: building runs the files above, so a person must read their changes \
             first and then run this again with --reviewed. The checks did not start."
        );
        return Ok(false);
    }

    println!("The checks:");
    let mut skipped = Vec::new();
    // The oldest Rust versions build in folders of their own, so they run beside the
    // linter and the documentation. The tests run alone: some of them measure time.
    let mut oldest = Vec::new();
    if options.quick {
        skipped.push("the tests and the oldest Rust versions (--quick)".to_string());
    } else {
        for (name, version, what) in [
            (
                "rust-1.88",
                "1.88",
                &["--workspace", "--exclude", "simf-gui"][..],
            ),
            ("rust-1.95", "1.95", &["-p", "simf-gui"][..]),
        ] {
            if runs("rustup", &["run", version, "cargo", "--version"]) {
                oldest.push((name, version, what));
            } else {
                skipped.push(format!(
                    "Rust {version}: `rustup toolchain install {version}`"
                ));
            }
        }
        if !runs("arduino-cli", &["version"]) {
            skipped.push(
                "the tests that build Arduino sketches, if SimF does not find arduino-cli"
                    .to_string(),
            );
        }
        for project in FIRMWARE {
            if !esp32c3_target(root, project) {
                skipped.push(format!(
                    "the tests that build ESP32-C3 programs, without the Rust version and \
                     the target of {project}/rust-toolchain.toml"
                ));
            }
        }
        for model in ["UA741.301", "lmx58b_lm2904b.lib"] {
            if !root.join("library/third-party").join(model).is_file() {
                skipped.push(format!(
                    "the circuits that need {model} (see library/third-party/README.md)"
                ));
            }
        }
    }
    let first = || -> Result<Vec<&'static str>> {
        let mut failed = Vec::new();
        for (name, args, env) in [
            ("format", &["fmt", "--all", "--check"][..], &[][..]),
            (
                "lint",
                &[
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--locked",
                    "--",
                    "-D",
                    "warnings",
                ],
                &[],
            ),
            (
                "documentation",
                &["doc", "--workspace", "--no-deps", "--locked"],
                &[("RUSTDOCFLAGS", "-D warnings")],
            ),
        ] {
            if !step(root, name, "cargo", args, env)? {
                failed.push(name);
            }
        }
        // (The older project, tests/firmware/esp32c3, was not written with the formatter.)
        let manifest = "tests/firmware/esp32c3-wifi/Cargo.toml";
        let args = ["fmt", "--manifest-path", manifest, "--check"];
        if !step(root, "format-esp32c3-wifi", "cargo", &args, &[])? {
            failed.push("format-esp32c3-wifi");
        }
        Ok(failed)
    };
    let second = || -> Result<Vec<&'static str>> {
        let mut failed = Vec::new();
        for (name, version, what) in &oldest {
            let mut args = vec!["run", version, "cargo", "check"];
            args.extend(*what);
            args.extend(["--all-targets", "--locked"]);
            let target = format!("target/{name}");
            if !step(
                root,
                name,
                "rustup",
                &args,
                &[("CARGO_TARGET_DIR", &target)],
            )? {
                failed.push(*name);
            }
        }
        Ok(failed)
    };
    let (first, second) = std::thread::scope(|scope| {
        let second = scope.spawn(second);
        (first(), second.join().expect("the checks do not panic"))
    });
    let mut failed = first?;
    failed.extend(second?);
    // The links of the Markdown files are one of the tests.
    let tests = ["test", "--workspace", "--locked", "--no-fail-fast"];
    if !options.quick && !step(root, "tests", "cargo", &tests, &[])? {
        failed.push("tests");
    }
    for what in &skipped {
        println!("  not checked: {what}");
    }
    if !failed.is_empty() {
        println!("\nFAILED: {}", failed.join(", "));
    } else if options.quick {
        println!("\nPassed so far. Before a commit, run `cargo xtask check` without --quick.");
    } else if skipped.is_empty() {
        println!("\nPASSED: every check.");
    } else {
        println!("\nPASSED: every check that ran. Say in the pull request what was not checked.");
    }
    Ok(failed.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(path: &str, deleted: bool) -> Findings {
        let mut findings = Findings::default();
        look_at_path(path, deleted, &mut findings);
        findings
    }

    #[test]
    fn files_that_must_not_be_committed_are_refused() {
        for name in [
            "library/third-party/UA741.301",
            "tests/sketches/blink/blink.HEX",
            "firmware.elf",
            ".env",
            "crates/simf-gui/.env.local",
            "deploy.pem",
        ] {
            assert_eq!(path(name, false).refused.len(), 1, "{name}");
            assert!(path(name, true).refused.is_empty(), "deleting {name}");
        }
        for name in [
            "library/third-party/README.md",
            ".env.example",
            "docs/src/gui.md",
            "crates/simf-netlist/tests/avr/blink.hex",
        ] {
            assert_eq!(path(name, false), Findings::default(), "{name}");
        }
    }

    #[test]
    fn what_a_build_runs_waits_for_a_person() {
        for name in [
            "crates/simf-gui/build.rs",
            "Cargo.toml",
            "Cargo.lock",
            ".cargo/config.toml",
            "tests/firmware/esp32c3/.cargo/config.toml",
            "tests/firmware/esp32c3/rust-toolchain.toml",
            "tests/firmware/esp32c3-wifi/Cargo.lock",
            "tests/firmware/esp32c3-wifi/.cargo/config.toml",
            "tests/firmware/esp32c3-wifi/rust-toolchain.toml",
        ] {
            assert_eq!(path(name, false).runs, [name]);
        }
        for name in [
            "crates/simf-core/src/lib.rs",
            "crates/simf-netlist/src/build.rs",
        ] {
            assert!(path(name, false).runs.is_empty(), "{name}");
        }
        for name in [
            ".github/workflows/ci.yml",
            "xtask/src/check.rs",
            "AGENTS.md",
        ] {
            assert_eq!(path(name, false).look.len(), 1, "{name}");
        }
        assert_eq!(path("crates/simf-core/tests/dc.rs", true).look.len(), 1);
    }

    #[test]
    fn a_diffs_added_lines_are_read_with_their_numbers() {
        let token = concat!("gh", "p_0123456789");
        let diff = format!(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
             @@ -3 +3,3 @@ fn f() {{\n-{token}\n+let t = \"{token}\";\n+++ b/not/a/file\n\
             +    #[ignore]\n@@ -20,0 +23 @@\n+#[allow(dead_code)]\n"
        );
        let mut findings = Findings::default();
        look_at_diff(&diff, &mut findings);
        // The removed token is not the change's, and the found one is not repeated.
        assert_eq!(
            findings.refused,
            ["src/a.rs:3: looks like a key or a token"]
        );
        assert_eq!(
            findings.look,
            [
                "src/a.rs:5: a test is switched off",
                "src/a.rs:23: a lint is silenced"
            ]
        );
    }

    #[test]
    fn options_are_read_and_mistakes_are_errors() {
        let read =
            |args: &[&str]| options(&args.iter().map(ToString::to_string).collect::<Vec<_>>());
        let all = read(&["--quick", "--reviewed", "--base", "main"]).unwrap();
        assert!(all.quick && all.reviewed);
        assert_eq!(all.base.as_deref(), Some("main"));
        assert!(read(&["--base"]).is_err());
        assert!(read(&["--base", "--output=x"]).is_err());
        assert!(read(&["--fix"]).is_err());
    }
}
