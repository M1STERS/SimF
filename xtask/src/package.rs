//! `cargo xtask package`: the files of a release, in `target/package/release`.
//!
//! On Windows only: the two programs, the notice of other people's licences, the portable ZIP,
//! the source, the installer (with `--msi`, by WiX's `wix`) and their SHA-256. Each is looked
//! at before it is called done. Nothing is published.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

/// The only target packages are made for.
const TARGET: &str = "x86_64-pc-windows-msvc";
const PROGRAMS: [&str; 2] = ["simf-gui", "simf"];
/// `simf_mcu::host::PORTABLE` and `simf_gui::updates::INSTALLED`: a test compares them.
const PORTABLE: &str = "SimF-data";
const INSTALLED: &str = "installed.txt";
const NOTICE: &str = "THIRD-PARTY-LICENSES.html";

pub fn run(root: &Path, args: &[String]) -> Result<bool> {
    let msi = match args {
        [] => false,
        [one] if one == "--msi" => true,
        _ => bail!("package takes only --msi"),
    };
    ensure!(cfg!(windows), "SimF is packaged on Windows");
    let version = env!("CARGO_PKG_VERSION");
    let notes = fs::read_to_string(root.join("CHANGELOG.md"))?;
    let notes = section(&notes, version)
        .with_context(|| format!("CHANGELOG.md has no section `## {version}`"))?;

    let work = root.join("target/package");
    let (files, out) = (work.join("files"), work.join("release"));
    for folder in [&files, &out] {
        if folder.exists() {
            fs::remove_dir_all(folder)
                .with_context(|| format!("cannot empty {}", folder.display()))?;
        }
        fs::create_dir_all(folder)?;
    }

    let homes = homes(root)?;
    // (A folder of its own: cargo makes a `release` in it.)
    let target = work.join("build");
    build(root, &target, &homes)?;
    for name in PROGRAMS {
        let built = target.join(TARGET).join(format!("release/{name}.exe"));
        let bytes = fs::read(&built).with_context(|| format!("no {}", built.display()))?;
        let window = name == "simf-gui";
        look_at_program(&bytes, window, &homes).with_context(|| format!("{name}.exe"))?;
        fs::copy(&built, files.join(format!("{name}.exe")))?;
    }
    fs::copy(root.join("LICENSE"), files.join("LICENSE.txt"))?;
    fs::write(files.join(NOTICE), licences(root)?)?;

    let base = format!("SimF-{version}");
    portable(&work, &files, &out, &base)?;
    source(root, &out, &base)?;
    if msi {
        installer(root, &files, &out, &base)?;
    }
    fs::write(out.join("SHA256SUMS.txt"), sums(&out)?)?;
    // (Beside them, not among them: it goes into the release's description.)
    fs::write(work.join("notes.md"), notes)?;

    println!("in {}:", out.display());
    let mut names: Vec<_> = fs::read_dir(&out)?.collect::<Result<_, _>>()?;
    names.sort_by_key(|file| file.file_name());
    for file in names {
        let size = file.metadata()?.len() as f64 / 1e6;
        println!("  {} ({size:.1} MB)", file.file_name().to_string_lossy());
    }
    if !msi {
        println!("without the installer: --msi makes it, and needs WiX 7 (`wix`)");
    }
    Ok(true)
}

/// The text under the heading of `version` in the changelog.
fn section(changelog: &str, version: &str) -> Option<String> {
    let mut lines = changelog.lines();
    lines.find(|line| *line == format!("## {version}"))?;
    let text: Vec<&str> = lines.take_while(|line| !line.starts_with("## ")).collect();
    let text = joined(&text).trim().to_string();
    (!text.is_empty()).then(|| text + "\n")
}

/// Markdown whose paragraphs and list items are one line each: SimF's window and GitHub's
/// releases show a line of the source as a line.
fn joined(lines: &[&str]) -> String {
    let mut text = String::new();
    let mut open = false;
    for line in lines {
        let words = line.trim();
        let begins = words.starts_with("- ") || words.starts_with('#');
        if !text.is_empty() {
            text.push(if open && !begins && !words.is_empty() {
                ' '
            } else {
                '\n'
            });
        }
        text.push_str(words);
        open = !words.is_empty() && !words.starts_with('#');
    }
    text
}

/// The folders whose names must not be in what is published, and what stands for them.
fn homes(root: &Path) -> Result<Vec<(PathBuf, &'static str)>> {
    let user = PathBuf::from(std::env::var_os("USERPROFILE").context("no USERPROFILE")?);
    let set = |name: &str, usual: &str| {
        std::env::var_os(name).map_or_else(|| user.join(usual), PathBuf::from)
    };
    // The narrowest last: of those that fit a path, rustc takes the last one given.
    Ok(vec![
        (user.clone(), "home"),
        (set("RUSTUP_HOME", ".rustup"), "rustup"),
        (set("CARGO_HOME", ".cargo"), "cargo"),
        (root.to_path_buf(), "simf"),
    ])
}

fn build(root: &Path, target: &Path, homes: &[(PathBuf, &str)]) -> Result<()> {
    // Joined to those of `.cargo/config.toml`, which RUSTFLAGS would take the place of.
    let mut flags: Vec<String> = homes
        .iter()
        .map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display()))
        .collect();
    // The program names its file of debugging information without its folder.
    flags.push("-Clink-arg=/PDBALTPATH:%_PDB%".into());
    let flags = serde_json::to_string(&flags)?;
    let done = Command::new("cargo")
        .current_dir(root)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .args(["build", "--release", "--locked", "--target", TARGET])
        .args(["-p", "simf-gui", "-p", "simf-cli", "--target-dir"])
        .arg(target)
        .arg("--config")
        .arg(format!("target.{TARGET}.rustflags={flags}"))
        .status()?;
    ensure!(done.success(), "the build failed");
    Ok(())
}

/// Checks what a program must be to run on another computer, and that it names no folder of
/// this one.
fn look_at_program(bytes: &[u8], window: bool, homes: &[(PathBuf, &str)]) -> Result<()> {
    let subsystem = subsystem(bytes).context("it is not a Windows program")?;
    ensure!(
        subsystem == if window { 2 } else { 3 },
        "its subsystem is {subsystem}: 2 opens no console, 3 has one"
    );
    let lower = bytes.to_ascii_lowercase();
    let has = |text: &str| {
        let text = text.to_ascii_lowercase();
        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        find(&lower, text.as_bytes()) || find(&lower, &wide)
    };
    for library in ["vcruntime140", "msvcp140", "api-ms-win-crt"] {
        ensure!(
            !has(library),
            "it needs {library}, which Windows may not have"
        );
    }
    for (folder, _) in homes {
        let folder = folder.display().to_string();
        for written in [folder.replace('/', "\\"), folder.replace('\\', "/")] {
            ensure!(!has(&written), "it names a folder of this computer");
        }
    }
    Ok(())
}

fn find(bytes: &[u8], text: &[u8]) -> bool {
    bytes.windows(text.len()).any(|part| part == text)
}

/// The subsystem of a program (PE format, the optional header's `Subsystem`).
fn subsystem(bytes: &[u8]) -> Option<u16> {
    let at = u32::from_le_bytes(bytes.get(0x3c..0x40)?.try_into().ok()?) as usize;
    (bytes.get(at..at + 4)? == b"PE\0\0").then_some(())?;
    // After the signature (4) and the file header (20), at 68 of the optional header.
    let field = bytes.get(at + 24 + 68..at + 24 + 70)?;
    Some(u16::from_le_bytes(field.try_into().ok()?))
}

/// Everything the two programs are built from that is not SimF's, with its licence.
fn licences(root: &Path) -> Result<String> {
    let told = output(
        Command::new("cargo")
            .current_dir(root)
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(["--filter-platform", TARGET]),
    )?;
    let data: Value = serde_json::from_slice(&told)?;
    // Each text once, with those it is for.
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut missing = Vec::new();
    let mut apache = None;
    let mut boost = None;
    let packages = shipped(&data)?;
    ensure!(packages.len() > 100, "only {} packages?", packages.len());
    for package in &packages {
        let said = |key: &str| package[key].as_str().unwrap_or_default();
        let who = format!("{} {} ({})", said("name"), said("version"), said("license"));
        let folder = Path::new(said("manifest_path"))
            .parent()
            .context("a folder")?;
        let mut found = false;
        for (path, own) in licence_files(folder)? {
            let bytes = fs::read(&path)?;
            let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
            let text = text.trim().to_string();
            if text.contains("Apache License") && text.contains("END OF TERMS AND CONDITIONS") {
                apache.get_or_insert_with(|| text.clone());
            }
            if text.starts_with("Boost Software License") {
                boost.get_or_insert_with(|| text.clone());
            }
            texts.entry(text).or_default().insert(who.clone());
            found |= own;
        }
        if !found {
            missing.push((package, who));
        }
    }
    // Published without a file of their own: their project's, kept here, or a licence whose words
    // name nobody.
    for (package, who) in missing {
        let licence = package["license"].as_str().unwrap_or_default();
        ensure!(
            !licence.contains(" AND ") || package["name"] == "epaint_default_fonts",
            "{who}: more than one licence, and no file"
        );
        let from = package["repository"].as_str().unwrap_or_default();
        // (Those files are the MIT licence: another one is given in its own words.)
        let known = OWN.iter().find(|(repository, _)| from.contains(repository));
        let own = known.filter(|_| licence.contains("MIT"));
        let text = if let Some((_, file)) = own {
            let text = fs::read_to_string(root.join("tools/package/licenses").join(file))?;
            text.replace("\r\n", "\n").trim().to_string()
        } else if licence.contains("Apache-2.0") {
            apache
                .clone()
                .context("no package has the Apache licence's text")?
        } else if licence == "BSL-1.0" {
            boost
                .clone()
                .context("no package has the Boost licence's text")?
        } else {
            bail!("{who} brings no licence file, and its licence's words are not known here");
        };
        texts.entry(text).or_default().insert(who);
    }
    let assets = root.join("crates/simf-gui/assets");
    for (file, who) in [
        (
            "fonts/OFL-AtkinsonHyperlegibleNext.txt",
            "The typeface Atkinson Hyperlegible Next (OFL-1.1)",
        ),
        (
            "fonts/OFL-AtkinsonHyperlegibleMono.txt",
            "The typeface Atkinson Hyperlegible Mono (OFL-1.1)",
        ),
        (
            "WebView2Loader-LICENSE.txt",
            "Microsoft's WebView2 loader (BSD-3-Clause)",
        ),
    ] {
        let text = fs::read_to_string(assets.join(file)).with_context(|| file.to_string())?;
        let text = text.replace("\r\n", "\n").trim().to_string();
        texts.entry(text).or_default().insert(who.into());
    }

    let mut page = String::from(HEAD);
    let mut parts: Vec<_> = texts.into_iter().collect();
    parts.sort_by_key(|(_, who)| who.first().cloned());
    for (text, who) in parts {
        page.push_str("<h2>");
        for (k, name) in who.iter().enumerate() {
            let between = if k == 0 { "" } else { "<br>" };
            write!(page, "{between}{}", escaped(name))?;
        }
        write!(page, "</h2>\n<pre>{}</pre>\n", escaped(&text))?;
    }
    // Rust's own library is in every program too.
    let sysroot = output(Command::new("rustc").args(["--print", "sysroot"]))?;
    let sysroot = PathBuf::from(String::from_utf8(sysroot)?.trim());
    let library = fs::read_to_string(sysroot.join("share/doc/rust/COPYRIGHT-library.html"))
        .context("this Rust has no COPYRIGHT-library.html")?;
    let body = (library.split_once("<body>"))
        .and_then(|(_, rest)| rest.split_once("</body>"))
        .context("COPYRIGHT-library.html has no body")?
        .0;
    write!(
        page,
        "<h1>The Rust standard library</h1>\n{body}\n</body></html>\n"
    )?;
    Ok(page)
}

/// The packages, not SimF's, that the two programs are linked from.
fn shipped(data: &Value) -> Result<Vec<&Value>> {
    let list = |value: &'static str| data[value].as_array().context("cargo metadata's packages");
    let packages: BTreeMap<&str, &Value> = (list("packages")?.iter())
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let nodes: BTreeMap<&str, &Value> = (data["resolve"]["nodes"].as_array())
        .context("cargo metadata's graph")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let mut to_do: Vec<&str> = packages
        .iter()
        .filter(|(_, p)| {
            ["simf-gui", "simf-cli"]
                .map(Value::from)
                .contains(&p["name"])
        })
        .map(|(id, _)| *id)
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = to_do.pop() {
        if !seen.insert(id) {
            continue;
        }
        let node = nodes.get(id).context("a package outside the graph")?;
        for dep in node["deps"].as_array().into_iter().flatten() {
            // Not what only tests or build scripts use.
            let kinds = dep["dep_kinds"].as_array().into_iter().flatten();
            if kinds.into_iter().any(|kind| kind["kind"].is_null()) {
                to_do.extend(dep["pkg"].as_str());
            }
        }
    }
    let ours = |p: &Value| p["source"].is_null();
    Ok((seen.into_iter().map(|id| packages[id]))
        .filter(|p| !ours(p))
        .collect())
}

/// The licence files of a package: its own, and those beside the fonts it brings (false).
fn licence_files(folder: &Path) -> Result<Vec<(PathBuf, bool)>> {
    let mut found = Vec::new();
    for file in fs::read_dir(folder)? {
        let path = file?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_ascii_lowercase();
        let begins = [
            "license",
            "licence",
            "copying",
            "unlicense",
            "notice",
            "copyright",
        ];
        if path.is_file() && begins.iter().any(|b| name.starts_with(b)) {
            found.push((path, true));
        }
    }
    let fonts = folder.join("fonts");
    if fonts.is_dir() {
        for file in fs::read_dir(fonts)? {
            let path = file?.path();
            if path.extension().is_some_and(|e| e == "txt") {
                found.push((path, false));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn escaped(text: &str) -> String {
    (text.replace('&', "&amp;").replace('<', "&lt;")).replace('>', "&gt;")
}

/// The ZIP to unpack and run: with its own folder for what SimF keeps.
fn portable(work: &Path, files: &Path, out: &Path, base: &str) -> Result<()> {
    let stage = work.join("portable");
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    let folder = stage.join(base);
    fs::create_dir_all(folder.join(PORTABLE))?;
    for file in fs::read_dir(files)? {
        let file = file?;
        fs::copy(file.path(), folder.join(file.file_name()))?;
    }
    let version = env!("CARGO_PKG_VERSION");
    let read_me = format!("SimF {version}, portable\n\n{READ_ME}");
    fs::write(folder.join("README.txt"), read_me.replace('\n', "\r\n"))?;
    // (Some programs unpack no empty folder.)
    fs::write(
        folder.join(PORTABLE).join("README.txt"),
        DATA.replace('\n', "\r\n"),
    )?;
    ensure!(
        !folder.join(INSTALLED).exists(),
        "{INSTALLED} would make a portable SimF update as an installed one"
    );
    let zip = out.join(format!("{base}-windows-x64-portable.zip"));
    // Windows' own tar, which writes ZIP files too; another one may come first in PATH.
    let system = std::env::var_os("SystemRoot").context("no SystemRoot")?;
    output(
        Command::new(PathBuf::from(system).join("System32/tar.exe"))
            .args(["-a", "-c", "-f"])
            .arg(&zip)
            .arg("-C")
            .arg(&stage)
            .arg(base),
    )?;
    let start = fs::read(&zip)?;
    ensure!(start.starts_with(b"PK"), "{} is no ZIP file", zip.display());
    Ok(())
}

/// The source of the commit that is checked out.
fn source(root: &Path, out: &Path, base: &str) -> Result<()> {
    let changed = output(
        Command::new("git")
            .current_dir(root)
            .args(["status", "--porcelain"]),
    )?;
    if !changed.is_empty() {
        println!("no source package: there are changes that are not committed");
        return Ok(());
    }
    output(
        Command::new("git")
            .current_dir(root)
            .args(["archive", "--format=zip"])
            .arg(format!("--prefix={base}/"))
            .arg("-o")
            .arg(out.join(format!("{base}-source.zip")))
            .arg("HEAD"),
    )?;
    Ok(())
}

/// The Windows installer, from `tools/package/simf.wxs`.
fn installer(root: &Path, files: &Path, out: &Path, base: &str) -> Result<()> {
    let about = "SimF's Windows installer put this SimF here: with this file, Help > Check for \
                 updates... can install a newer one.\r\n";
    fs::write(files.join(INSTALLED), about)?;
    let msi = out.join(format!("{base}-windows-x64.msi"));
    output(
        Command::new("wix")
            .args(["build", "-arch", "x64", "-pdbtype", "none"])
            .args(["-d", concat!("Version=", env!("CARGO_PKG_VERSION"))])
            .arg("-d")
            .arg(format!("Files={}", files.display()))
            .arg("-d")
            .arg(format!(
                "Icon={}",
                root.join("crates/simf-gui/assets/simf.ico").display()
            ))
            .arg("-o")
            .arg(&msi)
            .arg(root.join("tools/package/simf.wxs")),
    )
    .context("WiX 7 makes the installer")?;
    Ok(())
}

/// The SHA-256 of each file of `folder`, as `sha256sum` writes them.
fn sums(folder: &Path) -> Result<String> {
    let mut lines = Vec::new();
    for file in fs::read_dir(folder)? {
        let path = file?.path();
        let told = output(
            Command::new("certutil")
                .arg("-hashfile")
                .arg(&path)
                .arg("SHA256"),
        )?;
        let told = String::from_utf8_lossy(&told).into_owned();
        let sum = told
            .lines()
            .map(str::trim)
            .find(|l| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("certutil gives no SHA-256")?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        lines.push(format!("{sum}  {name}\n"));
    }
    lines.sort_by(|a, b| a[64..].cmp(&b[64..]));
    Ok(lines.concat())
}

/// What a program writes, if it ends well.
fn output(command: &mut Command) -> Result<Vec<u8>> {
    let name = command.get_program().to_string_lossy().into_owned();
    let done = (command.output()).with_context(|| format!("{name} does not start"))?;
    if !done.status.success() {
        let said = [done.stdout, done.stderr].concat();
        bail!("{name} failed:\n{}", String::from_utf8_lossy(&said));
    }
    Ok(done.stdout)
}

/// The licence files of projects whose packages come without: how their repository's address is
/// known, and the file in `tools/package/licenses`, as it was in that repository on 2026-12-28.
const OWN: [(&str, &str); 9] = [
    ("wravery/webview2-rs", "webview2-rs.txt"),
    ("/nano-gemm", "nano-gemm.txt"),
    ("/equator", "equator.txt"),
    ("/pulp", "pulp.txt"),
    ("/faer", "faer.txt"),
    ("emilk/egui", "egui.txt"),
    ("AccessKit/accesskit", "accesskit.txt"),
    ("knurling-rs/defmt", "defmt.txt"),
    ("aclysma/profiling", "profiling.txt"),
];

const HEAD: &str = "<!DOCTYPE html>
<html lang=\"en\"><head><meta charset=\"utf-8\"><title>SimF: other people's licences</title>
<style>body{font-family:sans-serif;max-width:60em;margin:2em auto;padding:0 1em}
h2{font-size:1em}pre{white-space:pre-wrap;background:#f4f4f4;color:#111;padding:1em}</style>
</head><body>
<h1>Other people's work in SimF</h1>
<p>SimF is free software under the GNU General Public License, version 3 or later (LICENSE.txt).
Its programs also have the work of the people below in them, each under its own licence.</p>
";

const READ_ME: &str = "simf-gui.exe  SimF: open this one.
simf.exe      SimF for the command line (simf --help).
SimF-data     Settings, themes, vendors' models and compiled sketches. Keep it beside the
              programs. Without it, SimF keeps them in your user folders.

To run Arduino sketches, install arduino-cli: https://arduino.github.io/arduino-cli/
To update, unpack the new version and move your SimF-data into its folder.

Guide, source code and problems: https://github.com/M1STERS/SimF
SimF is free software under the GNU GPL, version 3 or later: see LICENSE.txt. The work of others
that is in it is listed in THIRD-PARTY-LICENSES.html.
";

const DATA: &str = "What this portable SimF keeps: its settings, your themes, vendors' models and \
compiled sketches.
Without this folder, SimF uses your user folders.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_s_notes_are_its_section() {
        let log = "# Changelog\n\n## 0.2.0\n\n### New\n- b\n\n## 0.1.1\n- a\n";
        assert_eq!(section(log, "0.2.0").unwrap(), "### New\n- b\n");
        assert_eq!(section(log, "0.1.1").unwrap(), "- a\n");
        assert_eq!(section(log, "0.1"), None);
        let log = "## 1.0.0\n\nOne\ntwo\n\n### New\n- a\n  b\n- c\n";
        assert_eq!(
            section(log, "1.0.0").unwrap(),
            "One two\n\n### New\n- a b\n- c\n"
        );
    }

    /// The version that is built has its section, and a badge in the README.
    #[test]
    fn this_version_is_in_the_changelog_and_the_read_me() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let version = env!("CARGO_PKG_VERSION");
        let log = fs::read_to_string(root.join("CHANGELOG.md")).unwrap();
        assert!(section(&log, version).is_some(), "{version}");
        let read_me = fs::read_to_string(root.join("README.md")).unwrap();
        assert!(read_me.contains(&format!("version-{version}-informational")));
    }

    /// The names the programs look for.
    #[test]
    fn the_folder_and_the_marker_are_the_programs_own() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates");
        for (file, name) in [
            ("simf-mcu/src/host.rs", PORTABLE),
            ("simf-gui/src/updates.rs", INSTALLED),
        ] {
            let source = fs::read_to_string(root.join(file)).unwrap();
            assert!(source.contains(&format!("&str = \"{name}\";")), "{file}");
        }
    }

    /// A program of 0x200 bytes whose header is at 0x80.
    fn program(subsystem: u8, inside: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 0x200];
        bytes[0x3c] = 0x80;
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x80 + 24 + 68] = subsystem;
        bytes.extend(inside);
        bytes
    }

    #[test]
    fn a_program_that_would_not_do_is_refused() {
        let homes = [(PathBuf::from(r"C:\Users\somebody"), "home")];
        let look = |subsystem, window, inside: &[u8]| {
            look_at_program(&program(subsystem, inside), window, &homes).is_ok()
        };
        assert!(look(2, true, b"fine") && look(3, false, b"fine"));
        assert!(!look(3, true, b"") && !look(2, false, b""));
        assert!(!look(2, true, b"VCRUNTIME140.dll"));
        assert!(!look(2, true, br"c:\users\Somebody\x.rs"));
        assert!(!look(2, true, b"C:/Users/somebody/x.rs"));
        let wide: Vec<u8> = (r"C:\Users\somebody".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(!look(2, true, &wide));
        assert!(look_at_program(b"no program", true, &homes).is_err());
    }
}
