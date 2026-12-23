//! How a sketch is compiled, for clangd: arduino-cli's compilation database, cut short
//! from arduino-cli 1.5.1's, and avr-g++ 7.3's list of its own folders.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use simf_mcu::arduino::{ArduinoCli, CompileError, Compiler, Flags, Origin, Ran, Runner};

const FOLDERS: &str = "Using built-in specs.\r\n#include \"...\" search starts here:\r\n \
    /ignored\r\n#include <...> search starts here:\r\n /avr/lib/gcc/avr/7.3.0/include\r\n \
    /avr with space/include\r\nEnd of search list.\r\n# 1 \"NUL\"\r\n";

#[derive(Debug, Default)]
struct Stand {
    lines: Mutex<Vec<(PathBuf, Vec<String>)>>,
    /// What arduino-cli prints instead of writing a database.
    fails: Option<&'static str>,
}

impl Runner for Stand {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let words: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.lines
            .lock()
            .unwrap()
            .push((program.to_path_buf(), words.clone()));
        let ran = |stdout: &str, stderr: &str| {
            Ok(Ran {
                success: true,
                stdout: stdout.into(),
                stderr: stderr.into(),
            })
        };
        if words[0] != "compile" {
            return ran("", FOLDERS);
        }
        if let Some(said) = self.fails {
            return ran(said, "");
        }
        let build = words.iter().position(|w| w == "--build-path").unwrap();
        let build = Path::new(&words[build + 1]);
        std::fs::create_dir_all(build)?;
        let entry = |file: &str, more: &str| {
            format!(
                r#"{{"directory": "/d", "arguments": ["/avr/bin/avr-g++", "-c", "-g", "-Os",
                "-std=gnu++11", "-MMD", "-flto", "-mmcu=atmega328p", "-DARDUINO=10607",
                "-I/core", {more} "/b/sketch/{file}", "-o", "/b/sketch/{file}.o"],
                "file": "/b/sketch/{file}"}}"#
            )
        };
        let all = [
            entry("CDC.cpp", ""),
            entry("a.ino.cpp", r#""-I/libraries/EEPROM/src","#),
        ];
        let all = format!("[{}]", all.join(","));
        std::fs::write(build.join("compile_commands.json"), all)?;
        ran(r#"{"success": true}"#, "")
    }
}

fn sketch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-flags-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::write(dir.join("a/a.ino"), "void setup() {}\n").unwrap();
    std::fs::write(dir.join("lone.ino"), "void setup() {}\n").unwrap();
    dir
}

fn flags(dir: &Path, source: &str, stand: Stand) -> (Result<Flags, CompileError>, Arc<Stand>) {
    let stand = Arc::new(stand);
    let cli = ArduinoCli {
        program: "arduino-cli-here".into(),
        config: Some("settings.yaml".into()),
        origin: Origin::Path,
    };
    let compiler = Compiler::with(cli, dir.join("cache"), stand.clone());
    (compiler.flags(&dir.join(source), "arduino:avr:uno"), stand)
}

#[test]
fn a_sketchs_flags_are_the_databases_and_the_compilers_own_folders() {
    let dir = sketch("own");
    let (flags, stand) = flags(&dir, "a", Stand::default());
    let flags = flags.unwrap();
    assert_eq!(flags.driver, Path::new("/avr/bin/avr-g++"));
    // Nothing of the output, nor what clang does not know.
    assert_eq!(
        flags.arguments,
        [
            "--target=avr",
            "-g",
            "-Os",
            "-std=gnu++11",
            "-mmcu=atmega328p",
            "-DARDUINO=10607",
            "-I/core",
            "-I/libraries/EEPROM/src",
            "-isystem",
            "/avr/lib/gcc/avr/7.3.0/include",
            "-isystem",
            "/avr with space/include",
        ]
    );
    let lines = stand.lines.lock().unwrap();
    let cli = lines[0].1.join(" ");
    assert!(cli.contains("--fqbn arduino:avr:uno"), "{cli}");
    assert!(cli.contains("--only-compilation-database"), "{cli}");
    assert!(cli.contains("--config-file settings.yaml"), "{cli}");
    // Not in the folder of the builds, which go on from what is there.
    let build = lines[0].1.iter().position(|w| w == "--build-path").unwrap();
    assert!(!lines[0].1[build + 1].ends_with("build"), "{cli}");
    let (program, asked) = &lines[1];
    assert_eq!(program, Path::new("/avr/bin/avr-g++"));
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    assert_eq!(
        asked[..],
        ["-mmcu=atmega328p", "-x", "c++", "-E", "-v", null]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_lone_file_keeps_its_folder_on_the_include_path() {
    let dir = sketch("lone");
    let (flags, stand) = flags(&dir, "lone.ino", Stand::default());
    flags.unwrap();
    let line = stand.lines.lock().unwrap()[0].1.join(" ");
    let folder = format!("compiler.cpp.extra_flags=\"-I{}\"", dir.display());
    assert!(line.contains(&folder), "{line}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn why_there_are_none_is_arduino_clis() {
    let dir = sketch("fails");
    let stand = Stand {
        fails: Some(r#"{"success": false, "error": "platform not installed"}"#),
        ..Stand::default()
    };
    let (flags, _) = flags(&dir, "a", stand);
    let e = flags.unwrap_err().to_string();
    assert!(e.contains("platform not installed"), "{e}");
    std::fs::remove_dir_all(dir).unwrap();
}
