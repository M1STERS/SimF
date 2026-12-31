//! A new program for a board, made beside the schematic: an empty sketch for an
//! ATmega328P, an ATmega2560, an ESP32 or an ESP32-C3, or a small Rust project for an ESP32-C3
//! (from the example's files, with the crates it pins).

use std::io::ErrorKind;
use std::path::Path;

use simf_components::ComponentDef;

/// What a chip's programs are written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An Arduino sketch.
    Sketch,
    /// A Cargo project.
    Cargo,
}

/// An empty sketch, as the Arduino IDE starts one.
const SKETCH: &str = "void setup() {\n\n}\n\nvoid loop() {\n\n}\n";

/// The start of an ESP32-C3's program: what every one needs, and a loop that waits.
const MAIN: &str = r#"#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_hal::main]
async fn main(_spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    println!("Hello from the ESP32-C3");

    loop {
        Timer::after(Duration::from_secs(1)).await;
    }
}
"#;

/// The example's file `name`, its lines ended by `\n` alone.
macro_rules! example {
    ($name:literal) => {
        include_str!(concat!("../../../../examples/schematics/c3_blink/", $name))
            .replace("\r\n", "\n")
    };
}

/// The name of the example's package.
const EXAMPLE: &str = "name = \"c3_blink\"\n";

impl Kind {
    /// What the programs of the chip in `def` may be, the one offered first at the head;
    /// none without a chip, or with several.
    pub fn of(def: &ComponentDef) -> &'static [Self] {
        match def.mcus().as_slice() {
            [(_, "esp32c3")] => &[Self::Cargo, Self::Sketch],
            [(_, "atmega328p" | "atmega328p_tqfp" | "atmega2560" | "esp32")] => &[Self::Sketch],
            _ => &[],
        }
    }

    /// Its name, where there is a choice.
    pub fn name(self) -> &'static str {
        match self {
            Self::Sketch => "Arduino sketch",
            Self::Cargo => "Rust project",
        }
    }

    /// What it makes, in a sentence.
    pub fn about(self) -> &'static str {
        match self {
            Self::Sketch => "An empty sketch, saved beside the schematic.",
            Self::Cargo => {
                "A small Rust project (esp-hal on embassy), saved beside the schematic. \
                 Its first build downloads its crates."
            }
        }
    }

    /// What the part's `firmware` is for the program `name`, from the schematic's folder.
    pub fn firmware(self, name: &str) -> String {
        match self {
            Self::Sketch => format!("{name}/{name}.ino"),
            Self::Cargo => name.to_string(),
        }
    }

    /// The files of the program `name`, from its folder.
    fn files(self, name: &str) -> Vec<(String, String)> {
        match self {
            Self::Sketch => vec![(format!("{name}.ino"), SKETCH.into())],
            Self::Cargo => vec![
                ("Cargo.toml".into(), manifest(name)),
                ("Cargo.lock".into(), lock(name)),
                (".cargo/config.toml".into(), example!(".cargo/config.toml")),
                (
                    "rust-toolchain.toml".into(),
                    example!("rust-toolchain.toml"),
                ),
                (".gitignore".into(), example!(".gitignore")),
                ("src/main.rs".into(), MAIN.into()),
            ],
        }
    }

    /// Why `name` cannot be such a program's, if it cannot: it names the folder, and the
    /// sketch or the package.
    pub fn refuses(self, name: &str) -> Option<String> {
        let plain = name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !plain || name.len() > 63 {
            return Some(
                "Start with a letter, then only letters, digits, `_` and `-` (63 at most)".into(),
            );
        }
        let lower = name.to_ascii_lowercase();
        let device = ["con", "prn", "aux", "nul"].contains(&lower.as_str())
            || (lower.len() == 4
                && (lower.starts_with("com") || lower.starts_with("lpt"))
                && lower.ends_with(|c: char| c.is_ascii_digit()));
        // cargo refuses a keyword, and a package cannot be one of those it uses.
        let taken = self == Self::Cargo
            && (RESERVED.contains(&lower.as_str())
                || packages(&example!("Cargo.lock"))
                    .iter()
                    .any(|(p, _)| p.replace('_', "-") == lower.replace('_', "-")));
        (device || taken).then(|| format!("`{name}` is a reserved name: choose another"))
    }

    /// Makes the program `name` in `folder`; never over what is there.
    pub fn create(self, folder: &Path, name: &str) -> Result<(), String> {
        if let Some(why) = self.refuses(name) {
            return Err(why);
        }
        write(folder, name, self.files(name))
    }
}

/// Makes the folder `name` in `folder` with `files`; never over what is there, and all of
/// it or nothing.
fn write(folder: &Path, name: &str, files: Vec<(String, String)>) -> Result<(), String> {
    let home = folder.join(name);
    std::fs::create_dir(&home).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => format!("`{name}` is already there: choose another name"),
        _ => format!("Cannot make `{}`: {e}", home.display()),
    })?;
    for (file, text) in files {
        let path = home.join(file);
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|e| {
                // The folder was made here, so that nothing of anyone else's is in it.
                let _ = std::fs::remove_dir_all(&home);
                format!("Cannot write `{}`: {e}", path.display())
            })?;
    }
    Ok(())
}

/// Names cargo refuses for a package that is a program, or that would hide a crate every
/// program has.
const RESERVED: &[&str] = &[
    "abstract",
    "alloc",
    "as",
    "async",
    "await",
    "become",
    "box",
    "break",
    "build",
    "const",
    "continue",
    "core",
    "crate",
    "deps",
    "do",
    "dyn",
    "else",
    "enum",
    "examples",
    "extern",
    "false",
    "final",
    "fn",
    "for",
    "gen",
    "if",
    "impl",
    "in",
    "incremental",
    "let",
    "loop",
    "macro",
    "match",
    "mod",
    "move",
    "mut",
    "override",
    "priv",
    "proc_macro",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "std",
    "struct",
    "super",
    "test",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "unsized",
    "use",
    "virtual",
    "where",
    "while",
    "yield",
];

/// The example's manifest for the package `name`: without what is said of the example,
/// and its license, which is the example's own.
fn manifest(name: &str) -> String {
    example!("Cargo.toml")
        .lines()
        .skip_while(|l| l.starts_with('#'))
        .filter(|l| !l.starts_with("license"))
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        .replace(EXAMPLE, &format!("name = \"{name}\"\n"))
}

/// The entries of a lock file, each with its package's name, its blank line left out.
fn packages(lock: &str) -> Vec<(String, String)> {
    lock.split("\n[[package]]\n")
        .skip(1)
        .map(|entry| {
            let name = entry
                .strip_prefix("name = \"")
                .and_then(|rest| rest.split('"').next())
                .unwrap_or_default();
            (name.to_string(), entry.trim_end().to_string())
        })
        .collect()
}

/// The example's lock for the package `name`, its entry where cargo sorts it: cargo then
/// has nothing to write.
fn lock(name: &str) -> String {
    let text = example!("Cargo.lock");
    let head = text.split("\n[[package]]\n").next().unwrap_or_default();
    let mut entries = packages(&text);
    for (package, entry) in &mut entries {
        if package == "c3_blink" {
            *package = name.to_string();
            *entry = entry.replace(EXAMPLE, &format!("name = \"{name}\"\n"));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = head.to_string();
    for (_, entry) in entries {
        out.push_str("\n[[package]]\n");
        out.push_str(&entry);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use simf_components::Library;

    fn folder(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simf-new-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_program_that_cannot_be_written_whole_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("simf-new-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = [("a", "1"), ("a/b", "2")].map(|(f, t)| (f.to_string(), t.to_string()));
        let e = super::write(&dir, "blink", files.into()).unwrap_err();
        assert!(e.starts_with("Cannot write `"), "{e}");
        assert!(!dir.join("blink").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_chip_says_what_its_programs_are() {
        let library = Library::new(Vec::new());
        for (component, kinds) in [
            ("arduino_uno", &[Kind::Sketch][..]),
            ("arduino_nano", &[Kind::Sketch][..]),
            ("arduino_mega", &[Kind::Sketch][..]),
            ("atmega2560", &[Kind::Sketch][..]),
            ("atmega328p", &[Kind::Sketch][..]),
            ("esp32", &[Kind::Sketch][..]),
            ("esp32_devkit_v1", &[Kind::Sketch][..]),
            ("esp32c3", &[Kind::Cargo, Kind::Sketch]),
            ("esp32c3_devkit", &[Kind::Cargo, Kind::Sketch]),
            ("led", &[]),
        ] {
            let def = library.load(component).unwrap().unwrap();
            assert_eq!(Kind::of(&def), kinds, "{component}");
        }
    }

    #[test]
    fn a_program_is_made_and_never_over_another() {
        let dir = folder("made");
        Kind::Sketch.create(&dir, "blink").unwrap();
        let ino = dir.join(Kind::Sketch.firmware("blink"));
        assert_eq!(std::fs::read_to_string(&ino).unwrap(), SKETCH);
        std::fs::write(&ino, "mine").unwrap();
        for kind in [Kind::Sketch, Kind::Cargo] {
            let e = kind.create(&dir, "blink").unwrap_err();
            assert_eq!(e, "`blink` is already there: choose another name");
        }
        assert_eq!(std::fs::read_to_string(&ino).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(dir.join("blink")).unwrap().count(), 1);
        // A file of that name too.
        std::fs::write(dir.join("notes"), "").unwrap();
        assert!(Kind::Cargo.create(&dir, "notes").is_err());

        Kind::Cargo.create(&dir, "radio").unwrap();
        let manifest: toml::Table = std::fs::read_to_string(dir.join("radio/Cargo.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(manifest["package"]["name"].as_str(), Some("radio"));
        assert!(manifest["package"].get("license").is_none());
        assert!(manifest.contains_key("workspace"), "in none above it");
        for file in [
            "src/main.rs",
            ".cargo/config.toml",
            "rust-toolchain.toml",
            ".gitignore",
        ] {
            assert!(dir.join("radio").join(file).is_file(), "{file}");
        }
    }

    #[test]
    fn the_lock_is_the_examples_with_the_new_name_in_its_place() {
        let example = example!("Cargo.lock");
        assert_eq!(lock("c3_blink"), example);
        for name in ["aaa", "zzz"] {
            let made = lock(name);
            let names: Vec<String> = packages(&made).into_iter().map(|(n, _)| n).collect();
            assert!(names.is_sorted(), "{name}");
            assert_eq!(names.iter().filter(|n| *n == name).count(), 1);
            assert_eq!(names.len(), packages(&example).len());
            assert!(!made.contains("c3_blink"));
        }
    }

    #[test]
    fn a_name_is_one_the_tools_take() {
        for name in ["blink", "My_Sketch-2", "a"] {
            assert_eq!(Kind::Sketch.refuses(name), None, "{name}");
            assert_eq!(Kind::Cargo.refuses(name), None, "{name}");
        }
        let long = "a".repeat(64);
        for name in [
            "", "2x", "_x", "a b", "a/b", "..", "é", "a.b", "NUL", "com1", &long,
        ] {
            assert!(Kind::Sketch.refuses(name).is_some(), "{name}");
            assert!(Kind::Cargo.refuses(name).is_some(), "{name}");
        }
        // Crates and keywords are no trouble for a sketch.
        for name in ["loop", "esp-hal", "esp_hal", "test"] {
            assert_eq!(Kind::Sketch.refuses(name), None, "{name}");
            assert!(Kind::Cargo.refuses(name).is_some(), "{name}");
        }
    }

    #[test]
    #[ignore = "runs arduino-cli with its AVR core"]
    fn the_new_sketch_builds() {
        let dir = folder("sketch");
        Kind::Sketch.create(&dir, "blink").unwrap();
        let settings = simf_netlist::arduino::Settings::default();
        simf_netlist::arduino::Compiler::new(&settings)
            .unwrap()
            .compile(&dir.join("blink/blink.ino"), "arduino:avr:uno")
            .unwrap();
    }

    #[test]
    #[ignore = "runs cargo for the ESP32-C3's target; the first time it downloads crates"]
    fn the_new_rust_project_builds_and_its_lock_stays() {
        let dir = folder("cargo");
        Kind::Cargo.create(&dir, "radio").unwrap();
        let programs = simf_netlist::cargo::Settings::default()
            .builder()
            .unwrap()
            .build(&dir.join("radio"))
            .unwrap();
        assert_eq!(programs.len(), 1);
        let written = std::fs::read_to_string(dir.join("radio/Cargo.lock")).unwrap();
        assert_eq!(written, lock("radio"));
    }
}
