//! Compiling firmware with arduino-cli: finding it, the sketch folders SimF compiles,
//! the command lines, and reading its outputs (recorded by `cargo xtask regen-arduino`
//! in `tests/arduino`). The last tests run arduino-cli itself, and say they were skipped
//! when it is not installed (unless SIMF_REQUIRE_ARDUINO_CLI is set, as in
//! `cargo xtask test-arduino`, where they fail instead).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use simf_mcu::arduino::{
    ArduinoCli, Compiler, Lookup, Missing, Origin, PROGRAM, Platforms, Processes, Ran, Runner,
    Settings, cache_folder, missing, prepare,
};
use simf_mcu::progress::{Progress, Step};

/// A fresh, empty folder for test `name`.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("simf-mcu-arduino-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    std::path::absolute(dir).unwrap()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// An arduino-cli program file in `dir`.
fn program_in(dir: &Path) -> PathBuf {
    let program = dir.join(PROGRAM);
    write(&program, "");
    program
}

fn recorded(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/arduino/{name}.json")),
    )
    .unwrap()
}

/// `text` written inside a JSON string.
fn json_escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
}

// --- Finding arduino-cli ---

#[test]
fn arduino_cli_is_looked_for_given_then_in_the_variable_then_in_path_then_in_the_ide() {
    let dir = scratch("lookup");
    let given = program_in(&dir.join("given"));
    let variable = program_in(&dir.join("variable"));
    let on_path = program_in(&dir.join("bin"));
    let ide = program_in(&dir.join("ide"));
    let own = program_in(&dir.join("own"));
    let config = dir.join("home/.arduinoIDE/arduino-cli.yaml");
    let mut lookup = Lookup {
        given: Some(given.clone()),
        variable: Some(variable.clone()),
        path: vec![dir.join("empty"), dir.join("bin")],
        ide: vec![dir.join("no-ide").join(PROGRAM), ide.clone()],
        ide_config: Some(config.clone()),
        own: Some(own.clone()),
    };
    let found = |lookup: &Lookup| lookup.find().unwrap();
    assert_eq!(
        found(&lookup),
        ArduinoCli {
            program: given,
            origin: Origin::Given,
            config: None
        }
    );
    lookup.given = None;
    assert_eq!(found(&lookup).program, variable);
    assert_eq!(found(&lookup).origin, Origin::Variable);
    lookup.variable = None;
    assert_eq!(found(&lookup).program, on_path);
    assert_eq!(found(&lookup).origin, Origin::Path);
    lookup.path.clear();
    // The IDE's copy, without the IDE's settings while they do not exist...
    assert_eq!(
        found(&lookup),
        ArduinoCli {
            program: ide.clone(),
            origin: Origin::Ide,
            config: None
        }
    );
    // ...and with them once they do.
    write(&config, "board_manager:\n");
    assert_eq!(found(&lookup).config, Some(config));
    // SimF's own copy is the last, with arduino-cli's own settings.
    lookup.ide.clear();
    assert_eq!(
        found(&lookup),
        ArduinoCli {
            program: own,
            origin: Origin::Own,
            config: None
        }
    );
}

#[test]
fn a_given_path_that_does_not_exist_is_an_error_without_looking_further() {
    let dir = scratch("given-missing");
    let elsewhere = program_in(&dir.join("bin"));
    let missing = dir.join("nowhere").join(PROGRAM);
    let lookup = Lookup {
        given: Some(missing.clone()),
        variable: Some(elsewhere.clone()),
        path: vec![dir.join("bin")],
        ..Lookup::default()
    };
    assert_eq!(
        lookup.find().unwrap_err().to_string(),
        format!(
            "`--arduino-cli` names `{}`, which does not exist",
            missing.display()
        )
    );
    let lookup = Lookup {
        given: None,
        variable: Some(missing.clone()),
        path: vec![dir.join("bin")],
        ..Lookup::default()
    };
    assert_eq!(
        lookup.find().unwrap_err().to_string(),
        format!(
            "SIMF_ARDUINO_CLI names `{}`, which does not exist",
            missing.display()
        )
    );
}

#[test]
fn on_windows_a_path_given_without_exe_finds_the_program() {
    if !cfg!(windows) {
        return;
    }
    let dir = scratch("no-exe");
    let program = program_in(&dir);
    for lookup in [
        Lookup {
            given: Some(dir.join("arduino-cli")),
            ..Lookup::default()
        },
        Lookup {
            variable: Some(dir.join("arduino-cli")),
            ..Lookup::default()
        },
    ] {
        assert_eq!(lookup.find().unwrap().program, program);
    }
}

#[test]
fn when_arduino_cli_is_nowhere_the_error_says_how_to_install_it() {
    let lookup = Lookup {
        ide: vec![PathBuf::from("ide-a"), PathBuf::from("ide-b")],
        ..Lookup::default()
    };
    assert_eq!(
        lookup.find().unwrap_err().to_string(),
        "arduino-cli was not found, and SimF compiles source code with it: Help › Set up \
         Arduino boards… in SimF's window gets it, or install \
         arduino-cli (https://arduino.github.io/arduino-cli/latest/installation/) or the \
         Arduino IDE 2, which has a copy of it, then the core of your board \
         (`arduino-cli core update-index`, then `arduino-cli core install arduino:avr`, or \
         `esp32:esp32` for an ESP32). If it is installed elsewhere, give its path with `--arduino-cli` or in the variable \
         SIMF_ARDUINO_CLI. SimF looked in PATH, `ide-a` and `ide-b`."
    );
    assert!(
        Lookup::default()
            .find()
            .unwrap_err()
            .to_string()
            .ends_with("SimF looked in PATH.")
    );
}

#[test]
fn the_lookup_reads_the_variable_path_and_the_ides_folders() {
    let path = std::env::join_paths(["first", "second"]).unwrap();
    let lookup = Lookup::from_variables(Some(PathBuf::from("given")), |name| match name {
        "SIMF_ARDUINO_CLI" => Some(OsString::from("from-variable")),
        "PATH" => Some(path.clone()),
        "LOCALAPPDATA" => Some(OsString::from("local")),
        "ProgramFiles" => Some(OsString::from("programs")),
        "USERPROFILE" | "HOME" => Some(OsString::from("home")),
        _ => None,
    });
    assert_eq!(lookup.given, Some(PathBuf::from("given")));
    assert_eq!(lookup.variable, Some(PathBuf::from("from-variable")));
    assert_eq!(
        lookup.path,
        [PathBuf::from("first"), PathBuf::from("second")]
    );
    let resources = Path::new("Arduino IDE/resources/app/lib/backend/resources").join(PROGRAM);
    if cfg!(windows) {
        assert_eq!(
            lookup.ide,
            [
                Path::new("local/Programs").join(&resources),
                Path::new("programs").join(&resources)
            ]
        );
    } else if cfg!(target_os = "macos") {
        assert_eq!(
            lookup.ide,
            [PathBuf::from(
                "/Applications/Arduino IDE.app/Contents/Resources/app/lib/backend/resources/arduino-cli"
            )]
        );
    } else {
        assert!(lookup.ide.is_empty(), "{:?}", lookup.ide);
    }
    assert_eq!(
        lookup.ide_config,
        Some(Path::new("home/.arduinoIDE/arduino-cli.yaml").to_path_buf())
    );
    // An empty variable is no path.
    let empty = Lookup::from_variables(None, |name| {
        (name == "SIMF_ARDUINO_CLI").then(OsString::new)
    });
    assert_eq!(empty.variable, None);
}

#[test]
fn the_cache_folder_is_the_variables_or_the_systems() {
    let with = |vars: &[(&str, &str)]| {
        cache_folder(|name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        })
    };
    assert_eq!(
        with(&[
            ("SIMF_CACHE_DIR", "mine"),
            ("LOCALAPPDATA", "local"),
            ("HOME", "home")
        ]),
        Some(PathBuf::from("mine"))
    );
    let system = with(&[
        ("LOCALAPPDATA", "local"),
        ("HOME", "home"),
        ("XDG_CACHE_HOME", "xdg"),
    ]);
    if cfg!(windows) {
        assert_eq!(system, Some(Path::new("local").join("SimF").join("cache")));
    } else if cfg!(target_os = "macos") {
        assert_eq!(
            system,
            Some(Path::new("home/Library/Caches/SimF").to_path_buf())
        );
    } else {
        assert_eq!(system, Some(Path::new("xdg/simf").to_path_buf()));
        assert_eq!(
            with(&[("HOME", "home")]),
            Some(Path::new("home/.cache/simf").to_path_buf())
        );
    }
    assert_eq!(with(&[]), None);
}

// --- The sketch folders ---

#[test]
fn a_sketch_folder_and_its_main_ino_compile_where_they_are() {
    let dir = scratch("sketch-folder");
    let cache = dir.join("cache");
    write(
        &dir.join("blink/blink.ino"),
        "void setup() {}\nvoid loop() {}\n",
    );
    write(&dir.join("blink/tab.cpp"), "");
    for source in [dir.join("blink"), dir.join("blink/blink.ino")] {
        let prepared = prepare(&source, &cache, "arduino:avr:uno").unwrap();
        assert_eq!(prepared.sketch, dir.join("blink"), "{}", source.display());
        assert_eq!(prepared.include, None);
        assert!(prepared.copies.is_empty());
        assert!(prepared.build.starts_with(cache.join("arduino")));
        assert!(
            prepared.build.ends_with("build")
                && prepared
                    .build
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("blink-"),
            "{}",
            prepared.build.display()
        );
    }
    // A folder without its .ino is not a sketch.
    write(&dir.join("notes/readme.txt"), "");
    assert_eq!(
        prepare(&dir.join("notes"), &cache, "arduino:avr:uno")
            .unwrap_err()
            .to_string(),
        format!(
            "the folder `{}` is not an Arduino sketch: it has no `notes.ino`",
            dir.join("notes").display()
        )
    );
}

#[test]
fn a_lone_file_compiles_in_a_sketch_folder_of_its_own() {
    let dir = scratch("lone-file");
    let cache = dir.join("cache");
    let cases = [
        // (file, the generated sketch's name, the files in it: name and contents)
        ("project/blink.ino", "blink", vec![("blink.ino", "INO")]),
        (
            "motor.cpp",
            "motor",
            vec![("motor.ino", ""), ("motor.cpp", "CPP")],
        ),
        ("main.c", "main", vec![("main.ino", ""), ("main.c", "C")]),
        (
            "Upper/MOTOR.CPP",
            "MOTOR",
            vec![("MOTOR.ino", ""), ("MOTOR.cpp", "UP")],
        ),
        // A main .ino whose extension is not `.ino` is not the folder's sketch.
        ("Blink/Blink.INO", "Blink", vec![("Blink.ino", "INO2")]),
        // A name arduino-cli refuses becomes one it takes.
        (
            "odd/my motor.cpp",
            "my_motor",
            vec![("my_motor.ino", ""), ("my_motor.cpp", "SP")],
        ),
    ];
    for (file, name, files) in cases {
        let source = dir.join(file);
        let contents = files.last().unwrap().1;
        write(&source, contents);
        let prepared = prepare(&source, &cache, "arduino:avr:uno").unwrap();
        assert_eq!(prepared.sketch.file_name().unwrap(), name, "{file}");
        assert!(prepared.sketch.starts_with(cache.join("arduino")), "{file}");
        assert_eq!(prepared.include.as_deref(), source.parent(), "{file}");
        let mut listed: Vec<String> = fs::read_dir(&prepared.sketch)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        listed.sort();
        let mut expected: Vec<String> = files.iter().map(|(n, _)| n.to_string()).collect();
        expected.sort();
        assert_eq!(listed, expected, "{file}");
        for (n, text) in &files {
            assert_eq!(
                fs::read_to_string(prepared.sketch.join(n)).unwrap(),
                *text,
                "{file}: {n}"
            );
        }
        // The copy of the file maps back to it.
        let copy = prepared.sketch.join(files.last().unwrap().0);
        assert_eq!(prepared.copies, [(copy, source.clone())], "{file}");
    }
}

#[test]
fn a_copy_is_rewritten_only_when_its_source_changes() {
    let dir = scratch("copies");
    let cache = dir.join("cache");
    let source = dir.join("motor.cpp");
    write(&source, "int a;\n");
    let prepared = prepare(&source, &cache, "arduino:avr:uno").unwrap();
    let copy = prepared.sketch.join("motor.cpp");
    let ino = prepared.sketch.join("motor.ino");
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for file in [&copy, &ino] {
        fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    prepare(&source, &cache, "arduino:avr:uno").unwrap();
    for file in [&copy, &ino] {
        assert_eq!(
            fs::metadata(file).unwrap().modified().unwrap(),
            old,
            "{}",
            file.display()
        );
    }
    write(&source, "int b;\n");
    prepare(&source, &cache, "arduino:avr:uno").unwrap();
    assert_eq!(fs::read_to_string(&copy).unwrap(), "int b;\n");
    assert_eq!(fs::metadata(&ino).unwrap().modified().unwrap(), old);
}

#[test]
fn each_source_and_board_builds_in_its_own_folder() {
    let dir = scratch("build-folders");
    let cache = dir.join("cache");
    write(&dir.join("a/blink/blink.ino"), "");
    write(&dir.join("b/blink/blink.ino"), "");
    let build =
        |sketch: &str, board: &str| prepare(&dir.join(sketch), &cache, board).unwrap().build;
    let a = build("a/blink", "arduino:avr:uno");
    assert_eq!(a, build("a/blink", "arduino:avr:uno"));
    assert_ne!(a, build("b/blink", "arduino:avr:uno"));
    assert_ne!(a, build("a/blink", "arduino:avr:nano"));
}

// --- Running arduino-cli, with a stand-in that gives recorded outputs ---

/// Gives the recorded outputs, rewriting `/sketches/<name>` to `sketch` (so that
/// paths read as arduino-cli would give them for that folder), and records each call.
#[derive(Debug)]
struct Recorded {
    compile: String,
    version: String,
    calls: Mutex<Vec<Vec<String>>>,
}

impl Recorded {
    fn new(compile: &str) -> Self {
        Self {
            compile: recorded(compile),
            version: recorded("version"),
            calls: Mutex::new(Vec::new()),
        }
    }

    /// The compile output, with the recorded sketch's paths at `to` instead.
    fn at(mut self, from: &str, to: &Path) -> Self {
        self.compile = self
            .compile
            .replace(from, &json_escaped(&to.to_string_lossy()));
        self
    }
}

impl Runner for Recorded {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let mut call = vec![program.to_string_lossy().into_owned()];
        call.extend(args.iter().map(|a| a.to_string_lossy().into_owned()));
        self.calls.lock().unwrap().push(call);
        let stdout = if args[0] == "version" {
            &self.version
        } else {
            &self.compile
        };
        Ok(Ran {
            success: !stdout.contains("\"success\": false"),
            stdout: stdout.clone().into_bytes(),
            stderr: Vec::new(),
        })
    }
}

fn cli(origin: Origin, config: Option<PathBuf>) -> ArduinoCli {
    ArduinoCli {
        program: PathBuf::from("arduino-cli-here"),
        origin,
        config,
    }
}

#[test]
fn the_command_lines_compile_into_the_cache_and_ask_for_json() {
    let dir = scratch("commands");
    let cache = dir.join("cache");
    let sketch = dir.join("blink");
    write(&sketch.join("blink.ino"), "");
    let runner = Arc::new(Recorded::new("compile-ok"));
    let compiler = Compiler::with(cli(Origin::Path, None), cache.clone(), runner.clone());
    compiler.compile(&sketch, "arduino:avr:uno").unwrap();
    let build = prepare(&sketch, &cache, "arduino:avr:uno").unwrap().build;
    let calls = runner.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        [
            vec![
                "arduino-cli-here".to_string(),
                "compile".into(),
                "--fqbn".into(),
                "arduino:avr:uno".into(),
                "--build-path".into(),
                build.to_string_lossy().into_owned(),
                "--format".into(),
                "json".into(),
                sketch.to_string_lossy().into_owned(),
            ],
            vec![
                "arduino-cli-here".to_string(),
                "version".into(),
                "--format".into(),
                "json".into()
            ],
        ]
    );
    // The version is asked once.
    compiler.compile(&sketch, "arduino:avr:uno").unwrap();
    assert_eq!(runner.calls.lock().unwrap().len(), 3);
}

#[test]
fn the_ides_copy_reads_the_ides_settings_and_a_lone_file_its_folders_headers() {
    let dir = scratch("commands with spaces");
    let cache = dir.join("cache");
    let source = dir.join("my project/motor.cpp");
    write(&source, "");
    let config = dir.join("arduino-cli.yaml");
    let runner = Arc::new(Recorded::new("compile-ok"));
    let compiler = Compiler::with(
        cli(Origin::Ide, Some(config.clone())),
        cache.clone(),
        runner.clone(),
    );
    compiler.compile(&source, "arduino:avr:uno").unwrap();
    let prepared = prepare(&source, &cache, "arduino:avr:uno").unwrap();
    let include = format!("\"-I{}\"", dir.join("my project").display());
    let call = runner.calls.lock().unwrap()[0].clone();
    assert_eq!(
        call[1..],
        [
            "compile".to_string(),
            "--fqbn".into(),
            "arduino:avr:uno".into(),
            "--build-path".into(),
            prepared.build.to_string_lossy().into_owned(),
            "--format".into(),
            "json".into(),
            "--config-file".into(),
            config.to_string_lossy().into_owned(),
            "--build-property".into(),
            format!("compiler.c.extra_flags={include}"),
            "--build-property".into(),
            format!("compiler.cpp.extra_flags={include}"),
            prepared.sketch.to_string_lossy().into_owned(),
        ]
    );
}

#[test]
fn a_compile_gives_the_hex_the_board_and_the_versions() {
    let dir = scratch("compile-ok");
    let sketch = dir.join("blink");
    write(&sketch.join("blink.ino"), "");
    let runner = Arc::new(Recorded::new("compile-ok"));
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    let build = compiler.compile(&sketch, "arduino:avr:uno").unwrap();
    let folder = prepare(&sketch, &dir.join("cache"), "arduino:avr:uno")
        .unwrap()
        .build;
    assert_eq!(build.hex, folder.join("blink.ino.hex"));
    assert_eq!(build.board, "arduino:avr:uno");
    assert_eq!(build.board_name.as_deref(), Some("Arduino UNO"));
    assert_eq!(build.mcu.as_deref(), Some("atmega328p"));
    assert_eq!(build.f_cpu, Some(16e6));
    assert_eq!((build.flash, build.sram), (Some(752), Some(9)));
    assert_eq!(
        build.versions.to_string(),
        "arduino-cli 1.5.1, arduino:avr 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7"
    );
}

#[test]
fn a_compile_error_gives_each_diagnostic_at_its_file_and_line() {
    let dir = scratch("compile-error");
    let sketch = dir.join("broken");
    write(&sketch.join("broken.ino"), "");
    let runner = Arc::new(Recorded::new("compile-error").at("/sketches/broken", &sketch));
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    // The source as the caller names it, relative to where it runs, say.
    let error = compiler.compile(&sketch, "arduino:avr:uno").unwrap_err();
    let file = sketch.join("broken.ino");
    let file = file.display();
    assert_eq!(
        error.to_string(),
        format!(
            "arduino-cli could not compile `{}` for arduino:avr:uno (arduino-cli 1.5.1, \
             arduino:avr 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7):\n\
             {file}: In function 'void setup()':\n\
             {file}:7:1: error: expected ';' before '}}' token\n \
             }}\n \
             ^\n\
             {file}: In function 'void loop()':\n\
             {file}:10:3: error: 'undefinedThing' was not declared in this scope\n   \
             undefinedThing(3);\n   \
             ^~~~~~~~~~~~~~",
            sketch.display()
        )
    );
}

#[test]
fn a_context_line_is_given_once_for_the_errors_under_it() {
    // Both errors in setup(): "In function 'void setup()':" once, as the compiler
    // writes it.
    let dir = scratch("context");
    let sketch = dir.join("broken");
    write(&sketch.join("broken.ino"), "");
    let mut runner = Recorded::new("compile-error").at("/sketches/broken", &sketch);
    runner.compile = runner
        .compile
        .replace("In function 'void loop()':", "In function 'void setup()':");
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), Arc::new(runner));
    let message = compiler
        .compile(&sketch, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    assert_eq!(
        message.matches("In function 'void setup()':").count(),
        1,
        "{message}"
    );
    assert_eq!(message.matches(": error: ").count(), 2, "{message}");
}

#[test]
fn the_errors_of_a_lone_file_are_at_the_file_not_its_copy() {
    let dir = scratch("compile-error-copy");
    let source = dir.join("project/broken.ino");
    write(&source, "");
    let prepared = prepare(&source, &dir.join("cache"), "arduino:avr:uno").unwrap();
    let copy = prepared.sketch.join("broken.ino");
    let runner = Arc::new(Recorded::new("compile-error").at("/sketches/broken/broken.ino", &copy));
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    let message = compiler
        .compile(&source, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    assert!(
        message.contains(&format!("\n{}:7:1: error:", source.display())),
        "{message}"
    );
    assert!(!message.contains(&copy.display().to_string()), "{message}");
}

#[test]
fn a_file_the_compiler_names_otherwise_is_still_ours() {
    // arduino-cli may give a path in another spelling than SimF's (resolved, or in
    // another case on Windows): the same file is the same, here through `..`.
    let dir = scratch("spelled");
    let sketch = dir.join("broken");
    write(&sketch.join("broken.ino"), "");
    let elsewhere = sketch.join("..").join("broken");
    let runner = Arc::new(Recorded::new("compile-error").at("/sketches/broken", &elsewhere));
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    let message = compiler
        .compile(&sketch, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    let line = format!("\n{}:7:1: error:", sketch.join("broken.ino").display());
    assert!(message.contains(&line), "{line}\nnot in\n{message}");

    // A lone file's copy, likewise.
    let source = dir.join("project/broken.ino");
    write(&source, "");
    let prepared = prepare(&source, &dir.join("cache"), "arduino:avr:uno").unwrap();
    let name = prepared.sketch.file_name().unwrap().to_owned();
    let copy = prepared.sketch.join("..").join(name).join("broken.ino");
    let runner = Arc::new(Recorded::new("compile-error").at("/sketches/broken/broken.ino", &copy));
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    let message = compiler
        .compile(&source, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    let line = format!("\n{}:7:1: error:", source.display());
    assert!(message.contains(&line), "{line}\nnot in\n{message}");
}

#[test]
fn a_missing_platform_says_how_to_install_it() {
    let dir = scratch("platform-missing");
    let sketch = dir.join("blink");
    write(&sketch.join("blink.ino"), "");
    let runner = Arc::new(Recorded::new("platform-missing"));
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    let message = compiler
        .compile(&sketch, "arduino:megaavr:uno2018")
        .unwrap_err()
        .to_string();
    assert_eq!(
        message,
        format!(
            "`{}` is for the board arduino:megaavr:uno2018, whose platform `arduino:megaavr` is \
             not installed: Help › Set up Arduino boards… in SimF's window installs it, or run \
             `arduino-cli core update-index`, then `arduino-cli core install arduino:megaavr`",
            sketch.display()
        )
    );
    let platform = Missing::Platform("arduino:megaavr".into());
    assert_eq!(missing(&message), Some(platform));
}

#[test]
fn a_failure_without_a_compiler_message_says_how_to_see_the_step_that_failed() {
    let dir = scratch("no-message");
    let sketch = dir.join("blink");
    write(&sketch.join("blink.ino"), "");
    let runner = Arc::new(Recorded {
        compile: "{\"compiler_out\": \"\", \"compiler_err\": \"\", \"builder_result\": {}, \
                  \"success\": false, \"error\": \"Error during build: exit status 1\"}"
            .to_string(),
        version: recorded("version"),
        calls: Mutex::new(Vec::new()),
    });
    let compiler = Compiler::with(cli(Origin::Path, None), dir.join("cache"), runner);
    let message = compiler
        .compile(&sketch, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    assert!(
        message.ends_with(&format!(
            "\nError during build: exit status 1\n(arduino-cli gave no compiler message; \
             `arduino-cli compile -v --fqbn arduino:avr:uno \"{}\"` shows the step that \
             failed)",
            sketch.display()
        )),
        "{message}"
    );
}

#[test]
fn an_output_that_is_not_json_is_an_error_with_what_arduino_cli_said() {
    #[derive(Debug)]
    struct Garbled;
    impl Runner for Garbled {
        fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
            Ok(Ran {
                success: false,
                stdout: b"Error: unknown flag".to_vec(),
                stderr: b"usage: ...".to_vec(),
            })
        }
    }
    let dir = scratch("garbled");
    let sketch = dir.join("blink");
    write(&sketch.join("blink.ino"), "");
    let compiler = Compiler::with(
        cli(Origin::Path, None),
        dir.join("cache"),
        Arc::new(Garbled),
    );
    let message = compiler
        .compile(&sketch, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    assert_eq!(
        message,
        "arduino-cli (`arduino-cli-here`) gave an output SimF cannot read: Error: unknown \
         flag\nusage: ..."
    );
}

// --- With arduino-cli itself ---

/// arduino-cli as SimF finds it, or `None` (the test is skipped) if it is not installed,
/// unless SIMF_REQUIRE_ARDUINO_CLI is set.
fn installed(test: &str) -> Option<ArduinoCli> {
    match Lookup::system(None).find() {
        Ok(cli) => Some(cli),
        Err(e) if std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_some() => {
            panic!("{test}: SIMF_REQUIRE_ARDUINO_CLI is set, but {e}")
        }
        Err(_) => {
            eprintln!("skipped {test}: arduino-cli is not installed");
            None
        }
    }
}

fn our_sketch(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/arduino/sketches/{name}"))
}

#[test]
fn arduino_cli_compiles_our_blink_sketch() {
    let Some(cli) = installed("arduino_cli_compiles_our_blink_sketch") else {
        return;
    };
    let dir = scratch("real-blink");
    let compiler = Compiler::with(
        cli,
        dir.join("cache"),
        Arc::new(simf_mcu::arduino::Processes),
    );
    let build = compiler
        .compile(&our_sketch("blink"), "arduino:avr:uno")
        .unwrap();
    assert_eq!(build.mcu.as_deref(), Some("atmega328p"));
    assert_eq!(build.f_cpu, Some(16e6));
    let hex = fs::read_to_string(&build.hex).unwrap();
    assert!(
        hex.starts_with(':') && hex.trim_end().ends_with(":00000001FF"),
        "{hex}"
    );
    assert!(
        build.versions.to_string().starts_with("arduino-cli "),
        "{}",
        build.versions
    );
}

#[test]
fn arduino_cli_reports_our_broken_sketchs_errors() {
    let Some(cli) = installed("arduino_cli_reports_our_broken_sketchs_errors") else {
        return;
    };
    let dir = scratch("real-broken");
    let compiler = Compiler::with(
        cli,
        dir.join("cache"),
        Arc::new(simf_mcu::arduino::Processes),
    );
    let sketch = our_sketch("broken");
    let message = compiler
        .compile(&sketch, "arduino:avr:uno")
        .unwrap_err()
        .to_string();
    let file = sketch.join("broken.ino");
    for line in [
        format!(
            "{}:7:1: error: expected ';' before '}}' token",
            file.display()
        ),
        format!(
            "{}:10:3: error: 'undefinedThing' was not declared in this scope",
            file.display()
        ),
    ] {
        assert!(message.contains(&line), "{line}\nnot in\n{message}");
    }
}

// --- Installing the boards' platforms ---

/// An arduino-cli that says `said`, and keeps what it was run with.
#[derive(Debug)]
struct Says {
    said: Ran,
    calls: Mutex<Vec<String>>,
}

impl Says {
    fn new(success: bool, stdout: &str, stderr: &str) -> Arc<Self> {
        Arc::new(Self {
            said: Ran {
                success,
                stdout: stdout.into(),
                stderr: stderr.into(),
            },
            calls: Mutex::default(),
        })
    }
}

impl Runner for Says {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        self.calls.lock().unwrap().push(args.join(" "));
        Ok(self.said.clone())
    }
}

/// The platforms by the IDE's arduino-cli, which has settings of its own, as `runner` says.
fn platforms(test: &str, runner: Arc<Says>) -> (Platforms, PathBuf) {
    let dir = scratch(test);
    let config = dir.join("arduino-cli.yaml");
    write(&config, "");
    let lookup = Lookup {
        ide: vec![program_in(&dir.join("ide"))],
        ide_config: Some(config.clone()),
        ..Lookup::default()
    };
    let settings = Settings {
        lookup: Some(lookup),
        runner: Some(runner),
        ..Settings::default()
    };
    (Platforms::new(&settings).unwrap(), config)
}

#[test]
fn the_platforms_installed_are_read() {
    let stop = AtomicBool::new(false);
    for (said, ids) in [
        (
            r#"{"platforms": [{"id": "arduino:avr", "installed_version": "1.8.8"}, {"id": "esp32:esp32"}]}"#,
            vec!["arduino:avr", "esp32:esp32"],
        ),
        (r#"[{"id": "arduino:avr"}]"#, vec!["arduino:avr"]),
        (r#"{"platforms": null}"#, vec![]),
        (r#"{}"#, vec![]),
        ("null", vec![]),
    ] {
        let (by, _) = platforms("core-list", Says::new(true, said, ""));
        assert_eq!(by.installed(&stop).unwrap(), ids, "{said}");
    }
    let (by, _) = platforms("core-list", Says::new(true, "hello", ""));
    let said = by.installed(&stop).unwrap_err().to_string();
    assert!(said.contains("SimF cannot read: hello"), "{said}");
}

/// Where the IDE keeps them, and without the installer of USB drivers that asks for an
/// administrator.
#[test]
fn a_platform_is_installed_as_the_ide_would() {
    let stop = AtomicBool::new(false);
    let runner = Says::new(true, "", "");
    let (by, config) = platforms("core-install", runner.clone());
    by.update_index(&stop).unwrap();
    by.install("arduino:avr", &mut |_| {}, &stop).unwrap();
    let config = config.display();
    assert_eq!(
        *runner.calls.lock().unwrap(),
        [
            format!("core update-index --config-file {config}"),
            format!("core install --skip-post-install arduino:avr --config-file {config}"),
        ]
    );
    let runner = Says::new(false, "Downloading", "Error: no space left\n");
    let (by, _) = platforms("core-install", runner);
    let said = by.install("arduino:avr", &mut |_| {}, &stop).unwrap_err();
    assert_eq!(said.to_string(), "Error: no space left");
}

/// A real process: its lines come one by one, and Stop ends it long before it would.
#[test]
fn a_process_tells_its_lines_and_is_stopped() {
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/c")
    } else {
        ("sh", "-c")
    };
    let run = |script: &str, told: &mut dyn FnMut(&str), stop: &AtomicBool| {
        // (Each word by itself: cmd reads a quoted script in its own way.)
        let mut args: Vec<OsString> = vec![flag.into()];
        if cfg!(windows) {
            args.extend(script.split(' ').map(OsString::from));
        } else {
            args.push(script.into());
        }
        Processes.run_told(Path::new(shell), &args, told, stop)
    };
    let stop = AtomicBool::new(false);
    let mut lines = Vec::new();
    let mut told = |line: &str| lines.push(line.to_string());
    let ran = run("echo one&& echo two&& exit 3", &mut told, &stop).unwrap();
    assert!(!ran.success);
    assert_eq!(lines, ["one", "two"]);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout)
            .split_whitespace()
            .count(),
        2
    );

    let long = if cfg!(windows) {
        "echo begun&& ping -n 60 127.0.0.1"
    } else {
        "echo begun&& exec sleep 60"
    };
    let start = std::time::Instant::now();
    let mut told = |line: &str| stop.store(line == "begun" || stop.load(Relaxed), Relaxed);
    let ended = run(long, &mut told, &stop).unwrap_err();
    assert_eq!(ended.kind(), std::io::ErrorKind::Interrupted);
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

/// Leaves the files of a compile half done in the build folder, then waits to see how far
/// the compile is told to be.
#[derive(Debug)]
struct Halfway {
    progress: Progress,
    told: Mutex<Option<Step>>,
}

impl Runner for Halfway {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let at = args.iter().position(|a| a == "--build-path").unwrap();
        let build = Path::new(&args[at + 1]);
        // Before anything is known, its name is.
        assert_eq!(self.progress.now().unwrap().name, "blink");
        for file in [
            "sketch/blink.ino.cpp.merged",
            "libraries.cache",
            "sketch/blink.ino.cpp.o",
            "libraries/A/a.cpp.d",
            "libraries/A/b.cpp.d",
            "libraries/A/a.cpp.o",
        ] {
            write(&build.join(file), "");
        }
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(20) {
            let now = self.progress.now();
            if now.as_ref().is_some_and(|s| s.percent() > Some(50)) {
                *self.told.lock().unwrap() = now;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(std::io::Error::other("stopped halfway"))
    }
}

#[test]
fn a_compile_tells_how_far_it_is_while_it_runs() {
    let dir = scratch("progress");
    let program = dir.join("arduino-cli.exe");
    write(&program, "");
    write(&dir.join("blink/blink.ino"), "");
    let progress = Progress::default();
    let runner = Arc::new(Halfway {
        progress: progress.clone(),
        told: Mutex::new(None),
    });
    let settings = Settings {
        cli: Some(program),
        cache: Some(dir.join("cache")),
        runner: Some(runner.clone()),
        progress: progress.clone(),
        ..Settings::default()
    };
    let compiler = Compiler::new(&settings).unwrap();
    compiler
        .compile(&dir.join("blink/blink.ino"), "arduino:avr:uno")
        .unwrap_err();
    // The sketch is compiled (55 of 106 s) and one of its two library files (23 s more).
    let told = runner.told.lock().unwrap().clone().expect("told");
    assert_eq!((told.name.as_str(), told.percent()), ("blink", Some(62)));
    assert_eq!(progress.now(), None, "it is over");
}
