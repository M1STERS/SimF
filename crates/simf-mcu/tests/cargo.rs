//! Firmware built with cargo: finding it, what it is run with, what its messages give, and
//! its failures. A stand-in runs instead of cargo, except in the last test, which builds
//! SimF's ESP32-C3 firmware when its Rust target is installed.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use simf_mcu::arduino::{Ran, Runner};
use simf_mcu::cargo::{self, BuildError, Builder, Program};
use simf_mcu::progress::Progress;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("simf-cargo-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
}

fn vars(list: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> {
    let list: Vec<(String, OsString)> = list
        .iter()
        .map(|(k, v)| (k.to_string(), v.as_os_str().to_owned()))
        .collect();
    move |name| list.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
}

#[test]
fn cargo_is_found_where_it_is_given_first() {
    let dir = scratch("given");
    let given = dir.join("mine").join(cargo::PROGRAM);
    let named = dir.join("named").join(cargo::PROGRAM);
    touch(&given);
    touch(&named);
    let found = cargo::find(Some(given.clone()), vars(&[("SIMF_CARGO", &named)])).unwrap();
    assert_eq!(found, given);
}

#[test]
fn then_in_simf_cargo_then_on_path_then_in_cargos_home() {
    let dir = scratch("order");
    let named = dir.join("named").join(cargo::PROGRAM);
    let on_path = dir.join("bin");
    let home = dir.join("home");
    touch(&named);
    touch(&on_path.join(cargo::PROGRAM));
    touch(&home.join("bin").join(cargo::PROGRAM));
    let path = std::env::join_paths([dir.join("empty"), on_path.clone()]).unwrap();
    let path = PathBuf::from(path);
    let all = [
        ("SIMF_CARGO", named.as_path()),
        ("PATH", path.as_path()),
        ("CARGO_HOME", home.as_path()),
    ];
    assert_eq!(cargo::find(None, vars(&all)).unwrap(), named);
    assert_eq!(
        cargo::find(None, vars(&all[1..])).unwrap(),
        on_path.join(cargo::PROGRAM)
    );
    assert_eq!(
        cargo::find(None, vars(&all[2..])).unwrap(),
        home.join("bin").join(cargo::PROGRAM)
    );
}

#[test]
fn cargos_home_defaults_to_dot_cargo_in_the_users_home() {
    let dir = scratch("home");
    touch(&dir.join(".cargo").join("bin").join(cargo::PROGRAM));
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    assert_eq!(
        cargo::find(None, vars(&[(home, &dir)])).unwrap(),
        dir.join(".cargo").join("bin").join(cargo::PROGRAM)
    );
}

#[test]
fn a_cargo_given_that_does_not_exist_is_an_error_not_a_search() {
    let dir = scratch("missing");
    let on_path = dir.join("bin");
    touch(&on_path.join(cargo::PROGRAM));
    let gone = dir.join("gone").join(cargo::PROGRAM);
    let err = cargo::find(Some(gone.clone()), vars(&[("PATH", &on_path)])).unwrap_err();
    assert_eq!(
        err,
        BuildError::Missing {
            by: "--cargo",
            path: gone.clone()
        }
    );
    let err = cargo::find(None, vars(&[("SIMF_CARGO", &gone), ("PATH", &on_path)])).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "the cargo SIMF_CARGO names (`{}`) does not exist",
            gone.display()
        )
    );
}

#[test]
fn no_cargo_anywhere_says_how_to_install_rust() {
    let dir = scratch("none");
    let err = cargo::find(None, vars(&[("PATH", &dir), ("CARGO_HOME", &dir)])).unwrap_err();
    assert_eq!(err, BuildError::NotFound);
    assert_eq!(
        err.to_string(),
        "cargo was not found (SimF looked at SIMF_CARGO, in PATH and in cargo's home): \
         install Rust from https://rustup.rs"
    );
}

/// What a stand-in cargo was run with.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Call {
    folder: PathBuf,
    unset: Vec<String>,
    program: PathBuf,
    args: Vec<String>,
}

#[derive(Debug)]
struct Stand {
    ran: Ran,
    calls: Mutex<Vec<Call>>,
}

impl Stand {
    fn new(success: bool, stdout: &str, stderr: &str) -> Arc<Self> {
        Arc::new(Stand {
            ran: Ran {
                success,
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            },
            calls: Mutex::new(Vec::new()),
        })
    }
}

impl Runner for Stand {
    fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
        panic!("cargo is run in its project's folder");
    }

    fn run_in(
        &self,
        folder: &Path,
        unset: &[&str],
        program: &Path,
        args: &[OsString],
    ) -> std::io::Result<Ran> {
        self.calls.lock().unwrap().push(Call {
            folder: folder.to_path_buf(),
            unset: unset.iter().map(|s| s.to_string()).collect(),
            program: program.to_path_buf(),
            args: args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
        });
        Ok(self.ran.clone())
    }
}

fn project(name: &str) -> PathBuf {
    let dir = scratch(name);
    touch(&dir.join("Cargo.toml"));
    dir
}

/// cargo's JSON message for a built target.
fn artifact(name: &str, kind: &str, executable: Option<&str>) -> String {
    let exe = match executable {
        Some(e) => serde_json::Value::String(e.to_string()),
        None => serde_json::Value::Null,
    };
    serde_json::json!({
        "reason": "compiler-artifact",
        "target": { "kind": [kind], "name": name },
        "executable": exe,
        "fresh": false
    })
    .to_string()
}

#[test]
fn cargo_builds_release_with_json_messages_in_the_projects_folder() {
    let dir = project("args");
    let stand = Stand::new(true, &artifact("hello", "bin", Some("/t/hello")), "");
    let builder = Builder::with(PathBuf::from("cargo-here"), stand.clone());
    builder.build(&dir).unwrap();
    let calls = stand.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].folder, dir,
        "rustup reads rust-toolchain.toml from there"
    );
    assert_eq!(calls[0].program, PathBuf::from("cargo-here"));
    assert_eq!(
        calls[0].args,
        [
            "build",
            "--color",
            "never",
            "--release",
            "--message-format=json-render-diagnostics"
        ]
    );
}

#[test]
fn the_toolchain_and_build_settings_of_a_cargo_running_simf_are_not_passed_on() {
    // Under `cargo +1.88 test`, rustup sets RUSTUP_TOOLCHAIN: passed on, it would build
    // the firmware with 1.88, not its rust-toolchain.toml's.
    let dir = project("unset");
    let stand = Stand::new(true, &artifact("hello", "bin", Some("/t/hello")), "");
    Builder::with(PathBuf::from("cargo"), stand.clone())
        .build(&dir)
        .unwrap();
    let unset = stand.calls.lock().unwrap()[0].unset.clone();
    for name in [
        "RUSTUP_TOOLCHAIN",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_TARGET_DIR",
    ] {
        assert!(unset.iter().any(|u| u == name), "{name}");
    }
}

#[test]
fn the_programs_are_the_bin_targets_with_their_files() {
    let dir = project("bins");
    let stdout = [
        artifact("esp_hal", "lib", None),
        // An example has an executable too (a project may build its examples), but is
        // not one of its programs.
        artifact("demo", "example", Some("/t/demo")),
        artifact("hello", "bin", Some("/t/hello")),
        "not json: cargo prints only JSON on stdout, but a line that is not is skipped".to_string(),
        artifact("busy", "bin", Some("/t/busy")),
        r#"{"reason":"build-finished","success":true}"#.to_string(),
    ]
    .join("\n");
    let stand = Stand::new(true, &stdout, "");
    let programs = Builder::with(PathBuf::from("cargo"), stand)
        .build(&dir)
        .unwrap();
    assert_eq!(
        programs,
        vec![
            Program {
                name: "hello".into(),
                elf: PathBuf::from("/t/hello")
            },
            Program {
                name: "busy".into(),
                elf: PathBuf::from("/t/busy")
            },
        ]
    );
}

#[test]
fn a_failed_build_shows_cargos_rendered_errors_as_they_are() {
    let dir = project("failed");
    let stderr = "error[E0425]: cannot find value `x` in this scope\n --> src/bin/hello.rs:9:5\n";
    let stand = Stand::new(false, "", stderr);
    let err = Builder::with(PathBuf::from("cargo"), stand)
        .build(&dir)
        .unwrap_err();
    assert_eq!(
        err,
        BuildError::Failed {
            project: dir.clone(),
            details: stderr.trim_end().to_string()
        }
    );
    assert_eq!(
        err.to_string(),
        format!(
            "cargo could not build `{}`:\n{}",
            dir.display(),
            stderr.trim_end()
        )
    );
}

#[test]
fn a_missing_target_says_how_to_add_it() {
    let dir = project("target");
    let stderr = "   Compiling esp-hal v1.2.3\n\
        error[E0463]: can't find crate for `core`\n  |\n  = note: the \
        `riscv32imc-unknown-none-elf` target may not be installed\n  = help: consider \
        downloading the target with `rustup target add riscv32imc-unknown-none-elf`\n";
    let stand = Stand::new(false, "", stderr);
    let err = Builder::with(PathBuf::from("cargo"), stand)
        .build(&dir)
        .unwrap_err();
    assert_eq!(
        err,
        BuildError::MissingTarget {
            target: "riscv32imc-unknown-none-elf".into()
        }
    );
    assert_eq!(
        err.to_string(),
        "the Rust target `riscv32imc-unknown-none-elf` is not installed: run `rustup target \
         add riscv32imc-unknown-none-elf`"
    );
}

#[test]
fn a_folder_without_cargo_toml_is_not_built() {
    let dir = scratch("not-project");
    let stand = Stand::new(true, "", "");
    let err = Builder::with(PathBuf::from("cargo"), stand.clone())
        .build(&dir)
        .unwrap_err();
    assert_eq!(
        err,
        BuildError::NotProject {
            folder: dir.clone()
        }
    );
    assert_eq!(
        err.to_string(),
        format!(
            "`{}` is not a Cargo project: it has no Cargo.toml",
            dir.display()
        )
    );
    assert!(stand.calls.lock().unwrap().is_empty());
}

#[test]
fn a_build_with_no_program_is_an_error() {
    let dir = project("no-bin");
    let stand = Stand::new(true, &artifact("lib", "lib", None), "");
    let err = Builder::with(PathBuf::from("cargo"), stand)
        .build(&dir)
        .unwrap_err();
    assert_eq!(
        err,
        BuildError::NoProgram {
            project: dir.clone()
        }
    );
    assert_eq!(
        err.to_string(),
        format!(
            "cargo built `{}`, but it has no program (no bin target)",
            dir.display()
        )
    );
}

#[test]
fn cargo_that_cannot_be_run_is_an_error_naming_it() {
    #[derive(Debug)]
    struct Broken;
    impl Runner for Broken {
        fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
            unreachable!()
        }
        fn run_in(&self, _: &Path, _: &[&str], _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
            Err(std::io::Error::other("access denied"))
        }
    }
    let dir = project("broken");
    let err = Builder::with(PathBuf::from("cargo-here"), Arc::new(Broken))
        .build(&dir)
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "cargo (`cargo-here`) could not be run: access denied"
    );
}

#[test]
fn simfs_esp32c3_firmware_builds() {
    // The real cargo, on Phase 10's firmware workspace: its rust-toolchain.toml (1.99.1)
    // and target, whatever toolchain runs these tests.
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/firmware/esp32c3");
    let target = "riscv32imc-unknown-none-elf";
    let Ok(program) = cargo::find(None, |v| std::env::var_os(v)) else {
        eprintln!("skipped: cargo was not found");
        return;
    };
    let programs = match Builder::new(program).build(&project) {
        Err(BuildError::MissingTarget { target: t }) if t == target => {
            eprintln!("skipped: the target {target} is not installed");
            return;
        }
        other => other.unwrap(),
    };
    let mut names: Vec<&str> = programs.iter().map(|p| p.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "adc",
            "blinky",
            "boot_state",
            "busy",
            "button",
            "chip_facts",
            "delay",
            "echo",
            "echo0",
            "embassy",
            "hello",
            "i2c",
            "i2c_master",
            "i2c_restart",
            "i2c_slave_async",
            "interrupts",
            "pins",
            "pwm",
            "rgb",
            "rom_missing",
            "rwdt",
            "rwdt_boot",
            "sleep",
            "spi",
            "timers",
            "uart_async",
            "usb_echo",
            "watchdog"
        ]
    );
    for p in &programs {
        assert!(p.elf.is_file(), "{}", p.elf.display());
        assert!(p.elf.ends_with(format!("{target}/release/{}", p.name)));
    }
}

#[test]
fn a_real_process_runs_in_the_folder_without_the_variables_named() {
    // cargo runs this test with CARGO_MANIFEST_DIR and CARGO_PKG_NAME set: the child
    // must not see the first and must see the second.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
    let folder = scratch("run_in");
    let (program, script) = if cfg!(windows) {
        ("cmd", ["/C", "cd & set"])
    } else {
        ("sh", ["-c", "pwd; env"])
    };
    let args: Vec<OsString> = script.iter().map(OsString::from).collect();
    let ran = simf_mcu::arduino::Processes
        .run_in(&folder, &["CARGO_MANIFEST_DIR"], Path::new(program), &args)
        .unwrap();
    assert!(ran.success);
    let out = String::from_utf8_lossy(&ran.stdout);
    let first = out.lines().next().unwrap().trim();
    assert_eq!(
        std::fs::canonicalize(first).unwrap(),
        std::fs::canonicalize(&folder).unwrap()
    );
    assert!(
        !out.lines().any(|l| l.starts_with("CARGO_MANIFEST_DIR=")),
        "{out}"
    );
    assert!(
        out.lines().any(|l| l.starts_with("CARGO_PKG_NAME=")),
        "{out}"
    );
}

/// A folder with SimF's own copy of Rust.
fn own_copy(dir: &Path) -> PathBuf {
    let own = dir.join("own");
    touch(&cargo::own_program(&own));
    std::fs::create_dir_all(own.join("rustup")).unwrap();
    own
}

#[test]
fn simfs_own_copy_is_the_last_place() {
    let dir = scratch("own");
    let own = own_copy(&dir);
    let on_path = dir.join("bin");
    let lookup = cargo::Lookup {
        folders: vec![dir.join("empty"), on_path.clone()],
        own: Some(own.clone()),
        ..cargo::Lookup::default()
    };
    assert_eq!(lookup.find().unwrap(), cargo::own_program(&own));
    touch(&on_path.join(cargo::PROGRAM));
    assert_eq!(lookup.find().unwrap(), on_path.join(cargo::PROGRAM));
    // Where it goes.
    if cfg!(windows) {
        let found = cargo::own_folder(vars(&[("LOCALAPPDATA", &dir)]));
        assert_eq!(found, Some(dir.join("SimF").join("rust")));
    }
}

/// Rustup's book ("Installing multiple instances"): RUSTUP_HOME and CARGO_HOME say where an
/// installation is. Another Rust gets none of these.
#[test]
fn only_a_copy_of_its_own_runs_with_its_own_folders() {
    let dir = scratch("variables");
    let own = own_copy(&dir);
    let set = cargo::environment(&cargo::own_program(&own));
    let value = |name: &str| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
    assert_eq!(value("RUSTUP_HOME"), Some(own.join("rustup").into()));
    assert_eq!(value("CARGO_HOME"), Some(own.join("cargo").into()));
    let linker = "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER";
    assert_eq!(value(linker), Some("rust-lld".into()));
    // What it starts, such as a tool of one of its toolchains.
    let tool = own.join("rustup/toolchains/any/bin/rust-analyzer.exe");
    assert_eq!(cargo::environment(&tool), set);
    let home = dir.join(".cargo").join("bin").join(cargo::PROGRAM);
    touch(&home);
    assert_eq!(cargo::environment(&home), []);
}

/// The user's Rust may lack Microsoft's linker, or the target: then SimF's own copy builds.
#[test]
fn what_the_users_rust_lacks_the_tools_for_is_built_by_simfs_own() {
    #[derive(Debug)]
    struct Two(PathBuf, &'static str, Mutex<Vec<PathBuf>>);
    impl Runner for Two {
        fn run(&self, program: &Path, _: &[OsString]) -> std::io::Result<Ran> {
            self.2.lock().unwrap().push(program.to_path_buf());
            let own = program == self.0;
            let built = artifact("hello", "bin", Some("/t/hello"));
            Ok(Ran {
                success: own,
                stdout: if own { built.into() } else { Vec::new() },
                stderr: self.1.into(),
            })
        }
    }
    let dir = project("lacks");
    let own = own_copy(&dir);
    let mine = dir.join("bin").join(cargo::PROGRAM);
    touch(&mine);
    let build = |said: &'static str, own_folder: Option<&Path>| {
        let runner = Arc::new(Two(cargo::own_program(&own), said, Mutex::default()));
        let settings = cargo::Settings {
            lookup: Some(cargo::Lookup {
                folders: vec![dir.join("bin")],
                own: own_folder.map(Path::to_path_buf),
                ..cargo::Lookup::default()
            }),
            runner: Some(runner.clone()),
            ..cargo::Settings::default()
        };
        let built = settings.builder().unwrap().build(&dir);
        let ran = runner.2.lock().unwrap().clone();
        (built, ran)
    };
    // As rustc says it.
    let no_linker = "error: linker `link.exe` not found\n  |\n  = note: program not found\n";
    let no_target = "error[E0463]: can't find crate for `core`\n  = note: the \
                     `riscv32imc-unknown-none-elf` target may not be installed\n";
    for said in [no_linker, no_target] {
        let (built, ran) = build(said, Some(&own));
        assert_eq!(built.unwrap()[0].name, "hello");
        assert_eq!(ran, [mine.clone(), cargo::own_program(&own)]);
        // Without it, the error says what is missing, and the window knows it.
        let (built, ran) = build(said, None);
        assert!(cargo::missing(&built.unwrap_err().to_string()), "{said}");
        assert_eq!(ran, std::slice::from_ref(&mine));
    }
    // A mistake in the program is no reason to build it twice.
    let (built, ran) = build("error: expected `;`", Some(&own));
    let error = built.unwrap_err().to_string();
    assert!(error.contains("expected `;`") && !cargo::missing(&error));
    assert_eq!(ran, [mine]);
    assert!(cargo::missing(&BuildError::NotFound.to_string()));
}

/// cargo's error output, drawn as cargo 1.96 draws it with its progress always shown.
#[derive(Debug)]
struct Drawn {
    progress: Progress,
    told: Mutex<Vec<Option<u32>>>,
}

impl Runner for Drawn {
    fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
        panic!("cargo is run in its project's folder");
    }

    fn run_in_told(
        &self,
        _: &Path,
        _: &[&str],
        _: &Path,
        _: &[OsString],
        vars: &[(&str, &str)],
        told: &mut dyn FnMut(&str),
    ) -> std::io::Result<Ran> {
        assert!(vars.contains(&("CARGO_TERM_PROGRESS_WHEN", "always")));
        let stderr = "   Compiling a v1.0.0\n    Building [>    ] 1/8: b\r    \
                      Building [===> ] 6/8: hello\rerror: expected `;`\n";
        for piece in stderr.split(['\r', '\n']) {
            told(piece);
            let step = self.progress.now().unwrap();
            assert_eq!(step.name, "drawn");
            self.told.lock().unwrap().push(step.percent());
        }
        Ok(Ran {
            success: false,
            stdout: Vec::new(),
            stderr: stderr.into(),
        })
    }
}

#[test]
fn a_build_tells_cargos_count_and_its_errors_have_none_of_it() {
    let dir = project("told").join("drawn");
    touch(&dir.join("Cargo.toml"));
    let program = dir.join("cargo-here");
    touch(&program);
    let progress = Progress::default();
    let runner = Arc::new(Drawn {
        progress: progress.clone(),
        told: Mutex::new(Vec::new()),
    });
    let settings = cargo::Settings {
        cargo: Some(program),
        runner: Some(runner.clone()),
        progress: progress.clone(),
        ..cargo::Settings::default()
    };
    let error = settings.builder().unwrap().build(&dir).unwrap_err();
    let BuildError::Failed { details, .. } = &error else {
        panic!("{error}");
    };
    assert_eq!(details, "   Compiling a v1.0.0\nerror: expected `;`");
    let told = runner.told.lock().unwrap().clone();
    assert_eq!(told, [None, Some(12), Some(75), Some(75), Some(75)]);
    assert_eq!(progress.now(), None, "it is over");
}
