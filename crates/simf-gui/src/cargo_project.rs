//! Where a Cargo project's build reads its settings and puts its files, found by reading
//! the files as cargo does (the Cargo book's "Workspaces" and "Configuration"), with no
//! process started: the window asks once a second, and on its own thread at Play, where
//! a cargo run through rustup might first download a toolchain.

use std::path::{Component, Path, PathBuf};

use toml::{Table, Value};

/// The names of cargo's configuration file in a folder: where both are, cargo reads the
/// old one, without the extension.
const CONFIGS: [&str; 2] = [".cargo/config", ".cargo/config.toml"];

/// `path` from the root, its `.` and `..` resolved by name.
fn absolute(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

fn read(path: &Path) -> Option<Table> {
    std::fs::read_to_string(path).ok()?.parse().ok()
}

/// The folder of the workspace the project in `folder` is part of: its own if it has a
/// `[workspace]` or is in none; the one its `package.workspace` names; else the nearest
/// above it with a `[workspace]` that does not exclude it, or that the
/// `package.workspace` of a package above it names.
pub fn workspace_root(folder: &Path) -> PathBuf {
    let folder = absolute(folder);
    let manifest = read(&folder.join("Cargo.toml")).unwrap_or_default();
    if manifest.contains_key("workspace") {
        return folder;
    }
    let named = |manifest: &Table, folder: &Path| {
        let root = manifest.get("package")?.get("workspace")?.as_str()?;
        Some(absolute(&folder.join(root)))
    };
    if let Some(root) = named(&manifest, &folder) {
        return root;
    }
    folder
        .ancestors()
        .skip(1)
        .find_map(|above| {
            let manifest = read(&above.join("Cargo.toml"))?;
            match manifest.get("workspace") {
                Some(w) => (!excludes(w, above, &folder)).then(|| above.to_path_buf()),
                None => named(&manifest, above),
            }
        })
        .unwrap_or(folder)
}

/// Whether the `[workspace]` `workspace` of the folder `root` leaves `folder` out: under
/// a path of `exclude`, and under none of `members`.
fn excludes(workspace: &Value, root: &Path, folder: &Path) -> bool {
    let under = |key: &str| {
        workspace
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|p| folder.starts_with(absolute(&root.join(p))))
    };
    under("exclude") && !under("members")
}

/// The files outside the project in `folder` that change its build: its workspace's
/// manifest and lock, and cargo's configuration and the toolchain file (rustup looks for
/// it in the folders above too) of every folder above, with the configurations that
/// those, and the project's own, include.
pub fn files_above(folder: &Path) -> Vec<PathBuf> {
    let folder = absolute(folder);
    let root = workspace_root(&folder);
    let mut files = Vec::new();
    if root != folder {
        files.extend(["Cargo.toml", "Cargo.lock"].map(|f| root.join(f)));
    }
    for above in folder.ancestors().skip(1) {
        files.extend(CONFIGS.map(|f| above.join(f)));
        files.extend(["rust-toolchain.toml", "rust-toolchain"].map(|f| above.join(f)));
    }
    files.retain(|f| f.is_file());
    let own = CONFIGS.map(|f| folder.join(f));
    let configs: Vec<PathBuf> = folder
        .ancestors()
        .skip(1)
        .flat_map(|above| CONFIGS.map(|f| above.join(f)))
        .chain(own)
        .filter(|f| f.is_file())
        .collect();
    for inner in configs.iter().flat_map(|f| includes(f)) {
        if !files.contains(&inner) {
            files.push(inner);
        }
    }
    files
}

/// How deep configurations may include others: cargo refuses one that includes itself.
const DEEPEST: usize = 16;

/// The configurations that the configuration `config` of the file `file` includes, in
/// order (`include`: a path, or a table with `path` and `optional`, or an array of them),
/// relative to the folder the file is in, each with whether it may be missing. `None` if
/// that cannot be read.
fn included(file: &Path, config: &Table) -> Option<Vec<(PathBuf, bool)>> {
    let Some(include) = config.get("include") else {
        return Some(Vec::new());
    };
    let folder = file.parent()?;
    let one = std::slice::from_ref(include);
    include
        .as_array()
        .map_or(one, Vec::as_slice)
        .iter()
        .map(|v| {
            let path = v.as_str().or_else(|| v.get("path")?.as_str())?;
            let optional = v.get("optional").and_then(Value::as_bool);
            Some((absolute(&folder.join(path)), optional.unwrap_or(false)))
        })
        .collect()
}

/// The files the configuration `file` includes, and those they include.
pub fn includes(file: &Path) -> Vec<PathBuf> {
    fn add(file: &Path, deep: usize, found: &mut Vec<PathBuf>) {
        let inner = read(file).and_then(|config| included(file, &config));
        for (inner, _) in inner.into_iter().flatten() {
            if deep < DEEPEST && inner.is_file() && !found.contains(&inner) {
                found.push(inner.clone());
                add(&inner, deep + 1, found);
            }
        }
    }
    let mut found = Vec::new();
    add(file, 0, &mut found);
    found
}

/// `build.target-dir` as the configuration `file` gives it, itself or else in the last of
/// those it includes that does: relative to the folder above the one the file that says
/// it is in. `Some(None)` if none does; `None` if one cannot be read.
fn target_dir(file: &Path, deep: usize) -> Option<Option<PathBuf>> {
    let config = read(file)?;
    if let Some(dir) = config.get("build").and_then(|b| b.get("target-dir")) {
        let base = file.parent().and_then(Path::parent)?;
        return Some(Some(absolute(&base.join(dir.as_str()?))));
    }
    if deep == DEEPEST {
        return None;
    }
    for (inner, optional) in included(file, &config)?.iter().rev() {
        if *optional && !inner.exists() {
            continue;
        }
        if let Some(dir) = target_dir(inner, deep + 1)? {
            return Some(Some(dir));
        }
    }
    Some(None)
}

/// Where cargo, run in `folder` without the variables that say it (as SimF runs it:
/// [`simf_netlist::cargo::UNSET`]), puts what it builds: the `build.target-dir` of the
/// nearest configuration that has it, then of cargo's home `home`; else `target` at the
/// workspace's root. `None` if a configuration cannot be read.
pub fn target_folder(folder: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let folder = absolute(folder);
    let first = |files: [PathBuf; 2]| files.into_iter().find(|f| f.is_file());
    let configs = folder
        .ancestors()
        .filter_map(|above| first(CONFIGS.map(|f| above.join(f))))
        .chain(home.and_then(|h| first(["config", "config.toml"].map(|f| absolute(h).join(f)))));
    for file in configs {
        if let Some(dir) = target_dir(&file, 0)? {
            return Some(dir);
        }
    }
    Some(workspace_root(&folder).join("target"))
}

/// cargo's home: `CARGO_HOME`, else `.cargo` in the user's home.
pub fn home() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    var("CARGO_HOME").map(PathBuf::from).or_else(|| {
        let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        var(user).map(|h| PathBuf::from(h).join(".cargo"))
    })
}

/// A dependency of a project, as its manifest gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// Its name in the manifest.
    pub name: String,
    /// The crate's own name, if the manifest gives it another.
    pub package: Option<String>,
    /// The version asked for; empty if it gives none.
    pub version: String,
    pub features: Vec<String>,
    pub default_features: bool,
    /// Where it comes from, if not by its version from the registry: SimF leaves those
    /// as they are.
    pub from: Option<String>,
}

/// The dependencies that the manifest `text` gives a program: `[dependencies]`, then
/// those for some targets only. Why not, if it cannot be read.
pub fn dependencies(text: &str) -> Result<Vec<Dependency>, String> {
    let manifest: Table = text.parse().map_err(|e: toml::de::Error| {
        let line = e.span().map(|s| text[..s.start].matches('\n').count() + 1);
        let line = line.map(|l| format!("line {l}: ")).unwrap_or_default();
        format!("{line}{}", e.message())
    })?;
    let read = |table: Option<&Value>, target: Option<&str>| -> Vec<Dependency> {
        let entries = table.and_then(Value::as_table).into_iter().flatten();
        entries
            .map(|(name, v)| dependency(name, v, target))
            .collect()
    };
    let mut found = read(manifest.get("dependencies"), None);
    for (target, tables) in manifest
        .get("target")
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
    {
        found.extend(read(tables.get("dependencies"), Some(target)));
    }
    Ok(found)
}

fn dependency(name: &str, value: &Value, target: Option<&str>) -> Dependency {
    let has = |key: &str| value.get(key).is_some();
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let from = if has("workspace") {
        Some("from the workspace".to_string())
    } else if has("path") {
        Some("from a folder".to_string())
    } else if has("git") {
        Some("from git".to_string())
    } else if let Some(package) = text("package") {
        Some(format!("is the crate {package}"))
    } else if has("registry") || has("registry-index") {
        Some("from another registry".to_string())
    } else {
        target.map(|t| format!("for {t}"))
    };
    let features = value.get("features").and_then(Value::as_array);
    Dependency {
        name: name.to_string(),
        package: text("package").map(str::to_string),
        version: value.as_str().or(text("version")).unwrap_or("").to_string(),
        features: features
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect(),
        default_features: ["default-features", "default_features"]
            .iter()
            .find_map(|k| value.get(k)?.as_bool())
            .unwrap_or(true),
        from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `target_directory` as cargo itself gives it for the project in `folder`.
    fn cargos(folder: &Path) -> PathBuf {
        let cargo = simf_netlist::cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
        let mut command = std::process::Command::new(cargo);
        command
            .args([
                "metadata",
                "--no-deps",
                "--offline",
                "--format-version",
                "1",
            ])
            .current_dir(folder);
        for name in simf_netlist::cargo::UNSET {
            command.env_remove(name);
        }
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let after = text.split_once("\"target_directory\":\"").unwrap().1;
        PathBuf::from(after.split_once('"').unwrap().0.replace("\\\\", "\\"))
    }

    #[test]
    fn dependencies_are_read_in_every_form() {
        let text = r#"
[dependencies]
plain = "1.2"
table = { version = "=0.5.0", features = ["a", "b"], default-features = false }
dotted.version = "2"
dotted.features = ["c"]
shared.workspace = true
near = { path = "../near", version = "0.1" }
far = { git = "https://example.org/far" }
short = { package = "a-long-name", version = "3" }
private = { version = "4", registry = "mine" }

[dependencies.section]
version = "5"
default_features = false

[dev-dependencies]
tests = "1"

[build-dependencies]
builds = "1"

[target.'cfg(target_arch = "riscv32")'.dependencies]
chip = "6"
"#;
        let found = dependencies(text).unwrap();
        let said: Vec<String> = found
            .iter()
            .map(|d| {
                let default = if d.default_features {
                    ""
                } else {
                    " no default"
                };
                let from = d.from.as_deref().unwrap_or("-");
                format!(
                    "{} {} {}{default} {from}",
                    d.name,
                    d.version,
                    d.features.join("+")
                )
            })
            .collect();
        for one in [
            "plain 1.2  -",
            "table =0.5.0 a+b no default -",
            "dotted 2 c -",
            "shared   from the workspace",
            "near 0.1  from a folder",
            "far   from git",
            "short 3  is the crate a-long-name",
            "private 4  from another registry",
            "section 5  no default -",
            "chip 6  for cfg(target_arch = \"riscv32\")",
        ] {
            assert!(said.iter().any(|s| s == one), "{one}\nnot in {said:#?}");
        }
        assert_eq!(said.len(), 10);
        assert_eq!(dependencies("[package]\nname = \"x\"\n"), Ok(Vec::new()));
        let e = dependencies("[dependencies]\na = \n").unwrap_err();
        assert!(e.starts_with("line 2: "), "{e}");
    }

    #[test]
    fn the_target_folder_is_the_one_cargo_uses() {
        const PACKAGE: &str = "[package]\nname = \"fw\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        let dir = std::env::temp_dir().join(format!("simf-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = [
            ("alone/Cargo.toml", PACKAGE.to_string()),
            (
                "ws/Cargo.toml",
                "[workspace]\nmembers = [\"m/*\", \"part/in\"]\nexclude = [\"out\", \"part\"]\n"
                    .into(),
            ),
            ("ws/m/fw/Cargo.toml", PACKAGE.into()),
            ("ws/out/Cargo.toml", PACKAGE.into()),
            // In an excluded folder, but named as a member.
            ("ws/part/in/Cargo.toml", PACKAGE.replace("fw", "in")),
            // The configuration of a folder above, relative to that folder.
            (
                "cfg/.cargo/config.toml",
                "[build]\ntarget-dir = \"built/here\"\n".into(),
            ),
            ("cfg/fw/Cargo.toml", PACKAGE.into()),
            // A nearer one wins; one that does not say leaves it to those above.
            (
                "cfg/near/.cargo/config.toml",
                "[build]\ntarget-dir = \"near\"\n".into(),
            ),
            ("cfg/near/fw/Cargo.toml", PACKAGE.into()),
            ("cfg/quiet/.cargo/config.toml", "[build]\njobs = 2\n".into()),
            ("cfg/quiet/Cargo.toml", PACKAGE.into()),
            // Both names: cargo reads the old one.
            (
                "both/.cargo/config",
                "[build]\ntarget-dir = \"old\"\n".into(),
            ),
            (
                "both/.cargo/config.toml",
                "[build]\ntarget-dir = \"new\"\n".into(),
            ),
            ("both/Cargo.toml", PACKAGE.into()),
            // What a configuration includes: the last wins, itself over them; a path is
            // relative to the folder above the included file's.
            (
                "inc/.cargo/config.toml",
                "include = [\"a.toml\", \"sub/b.toml\", { path = \"no.toml\", optional = true }]\n"
                    .into(),
            ),
            ("inc/.cargo/a.toml", "[build]\ntarget-dir = \"a\"\n".into()),
            (
                "inc/.cargo/sub/b.toml",
                "[build]\ntarget-dir = \"b\"\n".into(),
            ),
            ("inc/Cargo.toml", PACKAGE.into()),
            (
                "over/.cargo/config.toml",
                "include = [\"a.toml\"]\n[build]\ntarget-dir = \"own\"\n".into(),
            ),
            ("over/.cargo/a.toml", "[build]\ntarget-dir = \"a\"\n".into()),
            ("over/Cargo.toml", PACKAGE.into()),
            // A package under one that names its workspace.
            (
                "under/root/Cargo.toml",
                "[workspace]\nmembers = [\"../a\", \"../a/sub\"]\n".into(),
            ),
            (
                "under/a/Cargo.toml",
                format!("{}workspace = \"../root\"\n", PACKAGE.replace("fw", "a")),
            ),
            ("under/a/sub/Cargo.toml", PACKAGE.into()),
            // The workspace the package names.
            (
                "named/root/Cargo.toml",
                "[workspace]\nmembers = [\"../fw\"]\n".into(),
            ),
            (
                "named/fw/Cargo.toml",
                format!("{PACKAGE}workspace = \"../root\"\n"),
            ),
        ];
        for (file, text) in &files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            if file.ends_with("Cargo.toml") && text.contains("[package]") {
                std::fs::create_dir_all(path.with_file_name("src")).unwrap();
                std::fs::write(path.with_file_name("src").join("main.rs"), "fn main() {}\n")
                    .unwrap();
            }
        }
        for (project, expected) in [
            ("alone", "alone/target"),
            ("ws/m/fw", "ws/target"),
            ("ws/out", "ws/out/target"),
            ("ws/part/in", "ws/target"),
            ("cfg/fw", "cfg/built/here"),
            ("cfg/near/fw", "cfg/near/near"),
            ("cfg/quiet", "cfg/built/here"),
            ("both", "both/old"),
            ("named/fw", "named/root/target"),
            ("inc", "inc/.cargo/b"),
            ("over", "over/own"),
            ("under/a/sub", "under/root/target"),
        ] {
            let folder = dir.join(project);
            let found = target_folder(&folder, home().as_deref()).unwrap();
            assert_eq!(found, absolute(&dir.join(expected)), "{project}");
            assert_eq!(found, absolute(&cargos(&folder)), "{project}: cargo's own");
        }
        let watched = files_above(&dir.join("inc"));
        for file in ["inc/.cargo/a.toml", "inc/.cargo/sub/b.toml"] {
            assert!(watched.contains(&absolute(&dir.join(file))), "{watched:?}");
        }
        // cargo's home is asked last, its paths relative to the folder it is in.
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(
            dir.join("home/config.toml"),
            "[build]\ntarget-dir = \"shared\"\n",
        )
        .unwrap();
        let with_home = |project: &str| target_folder(&dir.join(project), Some(&dir.join("home")));
        assert_eq!(with_home("alone"), Some(absolute(&dir.join("shared"))));
        assert_eq!(
            with_home("cfg/fw"),
            Some(absolute(&dir.join("cfg/built/here")))
        );
        // A configuration that cannot be read: no answer.
        std::fs::write(dir.join("both/.cargo/config"), "[build\n").unwrap();
        assert_eq!(target_folder(&dir.join("both"), None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
