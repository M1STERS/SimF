//! `clangd` for a sketch: where it is, and the sketch as one C++ file, as arduino-cli
//! makes it to compile it.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde_json::{Value, json};
use simf_netlist::arduino::{Flags, Lookup, Origin};

use super::highlight::{Language, Token, highlight};
use super::lsp::{Link, Reads, Setup};

const PROGRAM: &str = if cfg!(windows) {
    "clangd.exe"
} else {
    "clangd"
};

/// The variable that names clangd.
const VARIABLE: &str = "SIMF_CLANGD";

/// Finds clangd: `SIMF_CLANGD` (there or not: its start says when it is not), then `PATH`, read through `var`, then beside the Arduino
/// IDE's arduino-cli, as `lookup` finds it.
pub fn find(var: impl Fn(&str) -> Option<OsString>, lookup: &Lookup) -> Option<PathBuf> {
    if let Some(given) = var(VARIABLE).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(given));
    }
    let path = var("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&path).map(|folder| folder.join(PROGRAM));
    let ide = Lookup {
        given: None,
        variable: None,
        path: Vec::new(),
        ..lookup.clone()
    };
    let ide = ide.find().ok().filter(|cli| cli.origin == Origin::Ide);
    let ide = ide.map(|cli| cli.program.with_file_name(PROGRAM));
    on_path.chain(ide).find(|p| p.is_file())
}

/// What clangd is started with.
const ARGUMENTS: [&str; 7] = [
    // Only the files shown are read.
    "--background-index=false",
    "--clang-tidy=false",
    "--header-insertion=never",
    "--limit-results=200",
    // One row for all the `print`s, or they hide `println`.
    "--completion-style=bundled",
    "--log=error",
    // Few files are open: more threads would only take from a live run.
    "-j=2",
];

/// How the clangd at `program` is started.
pub fn setup(program: PathBuf) -> Setup {
    Setup {
        name: "clangd".into(),
        start: Arc::new(move || {
            let mut command = Command::new(&program);
            command.args(ARGUMENTS);
            Link::start(command)
                .map_err(|e| io::Error::new(e.kind(), format!("`{}`: {e}", program.display())))
        }),
        root: None,
        options: Value::Null,
        reads: Reads::AFile,
    }
}

/// The settings that have `files` read with `flags`.
pub fn settings<'a>(files: impl IntoIterator<Item = &'a Path>, flags: &Flags) -> Value {
    let mut changes = serde_json::Map::new();
    for file in files {
        let mut line = vec![flags.driver.to_string_lossy().into_owned()];
        let is = |kinds: &[&str]| {
            let kind = file.extension().unwrap_or_default().to_string_lossy();
            kinds.contains(&kind.to_ascii_lowercase().as_str())
        };
        let c = is(&["c"]);
        let arguments = flags.arguments.iter();
        line.extend(
            arguments
                .filter(|a| !(c && a.starts_with("-std=")))
                .cloned(),
        );
        line.extend(["-x", if c { "c" } else { "c++" }].map(String::from));
        if is(&["h", "hpp"]) {
            // A sketch has it included before its headers.
            line.extend(["-include", "Arduino.h"].map(String::from));
        }
        let name = file.to_string_lossy().into_owned();
        line.push(name.clone());
        let folder = file.parent().unwrap_or(Path::new("")).to_string_lossy();
        let change = json!({"workingDirectory": folder, "compilationCommand": line});
        changes.insert(name, change);
    }
    json!({"compilationDatabaseChanges": changes})
}

/// A piece of a file in the joined text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece {
    file: usize,
    /// Where it starts in its file and in the joined text, and its length.
    from: usize,
    at: usize,
    length: usize,
}

/// A sketch's `.ino` files as one C++ text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Joined {
    pub text: String,
    pieces: Vec<Piece>,
}

impl Joined {
    /// Joins `texts`, the main file's first and the others in the order of their names, as
    /// arduino-cli does: after `#include <Arduino.h>`, with the prototypes of the
    /// functions before the first of them, so that one may be used above where it is.
    pub fn new(texts: &[&str]) -> Self {
        let mut joined = Self {
            text: "#include <Arduino.h>\n".into(),
            pieces: Vec::new(),
        };
        let mut first = None;
        let mut prototypes = String::new();
        for (file, text) in texts.iter().enumerate() {
            for function in functions(text) {
                first.get_or_insert((file, function.start));
                prototypes.push_str(&text[function]);
                prototypes.push_str(";\n");
            }
        }
        for (file, text) in texts.iter().enumerate() {
            let cut = first.filter(|(f, _)| *f == file).map_or(0, |(_, at)| at);
            joined.piece(file, text, 0..cut);
            if first.is_some_and(|(f, _)| f == file) {
                joined.text.push('\n');
                joined.text.push_str(&prototypes);
            }
            joined.piece(file, text, cut..text.len());
            joined.text.push('\n');
        }
        joined
    }

    fn piece(&mut self, file: usize, text: &str, range: std::ops::Range<usize>) {
        self.pieces.push(Piece {
            file,
            from: range.start,
            at: self.text.len(),
            length: range.len(),
        });
        self.text.push_str(&text[range]);
    }

    /// Where the byte `at` of the file `file` is in the joined text.
    pub fn place(&self, file: usize, at: usize) -> Option<usize> {
        let holds = |p: &&Piece| p.file == file && (p.from..=p.from + p.length).contains(&at);
        let piece = self.pieces.iter().rfind(holds)?;
        Some(piece.at + at - piece.from)
    }
}

/// The heads of the functions that `text` defines outside of any braces: `int f(int a)`.
fn functions(text: &str) -> Vec<std::ops::Range<usize>> {
    // Nothing in a comment, a string or a directive counts.
    let mut code = text.as_bytes().to_vec();
    for (range, token) in highlight(text, Language::Cpp) {
        if matches!(token, Token::Comment | Token::String | Token::Directive) {
            code[range].iter_mut().for_each(|b| *b = b' ');
        }
    }
    // A directive goes on in the next line after a `\\`.
    let mut goes_on = false;
    for (start, line) in lines(text) {
        if goes_on || line.trim_start().starts_with('#') {
            code[start..start + line.len()].fill(b' ');
            goes_on = line.trim_end().ends_with('\\');
        }
    }
    let mut found = Vec::new();
    let (mut depth, mut start) = (0_usize, 0);
    for (k, &byte) in code.iter().enumerate() {
        match byte {
            b'{' => {
                if depth == 0 {
                    found.extend(head(&code, start..k));
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                start = k + 1;
            }
            b';' if depth == 0 => start = k + 1,
            _ => {}
        }
    }
    found
}

fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    text.split_inclusive('\n').map(move |line| {
        let at = start;
        start += line.len();
        (at, line)
    })
}

/// The part of `range` that is a function's head, if it is one that a prototype may
/// repeat: a default argument is given once.
fn head(code: &[u8], range: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let text = std::str::from_utf8(&code[range.clone()]).ok()?;
    let start = range.start + text.len() - text.trim_start().len();
    let text = text.trim();
    let words = text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
    let no = [
        "class",
        "struct",
        "enum",
        "union",
        "namespace",
        "template",
        "extern",
        "static",
        "constexpr",
        "operator",
    ];
    let name = text.split('(').next()?;
    // `int f(…)`: a type and a name, not a member's (`A::f`) or a value (`x = …`).
    let named = name.split_whitespace().count() >= 2 || name.contains(['*', '&']);
    (text.ends_with(')')
        && named
        && !name.contains(':')
        && !text.contains('=')
        && !words.into_iter().any(|w| no.contains(&w)))
    .then(|| start..start + text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clangd_is_the_one_given_or_on_the_path_or_the_ides() {
        let dir = std::env::temp_dir().join(format!("simf-clangd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["given", "path", "ide", "empty"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            if folder != "empty" {
                std::fs::write(dir.join(folder).join(PROGRAM), "").unwrap();
            }
        }
        let cli = simf_netlist::arduino::PROGRAM;
        std::fs::write(dir.join("ide").join(cli), "").unwrap();
        let lookup = Lookup {
            ide: vec![dir.join("ide").join(cli)],
            ..Lookup::default()
        };
        let found = |given: Option<&str>, path: &str, lookup: &Lookup| {
            let var = |name: &str| match name {
                VARIABLE => given.map(|g| dir.join(g).join(PROGRAM).into_os_string()),
                "PATH" => Some(dir.join(path).into_os_string()),
                _ => None,
            };
            let found = find(var, lookup)?;
            Some(found.parent()?.file_name()?.to_string_lossy().into_owned())
        };
        assert_eq!(
            found(Some("given"), "path", &lookup).as_deref(),
            Some("given")
        );
        assert_eq!(found(None, "path", &lookup).as_deref(), Some("path"));
        assert_eq!(found(None, "empty", &lookup).as_deref(), Some("ide"));
        assert_eq!(found(None, "empty", &Lookup::default()), None);
        // One given that is not there: not another in its place, and its start says so.
        assert_eq!(
            found(Some("empty"), "path", &lookup).as_deref(),
            Some("empty")
        );
        let program = dir.join("empty").join(PROGRAM);
        let error = (setup(program.clone()).start)().unwrap_err().to_string();
        assert!(error.contains(&program.display().to_string()), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_sketchs_files_are_one_text_whose_places_are_known() {
        let main = "// caf\u{e9}\nint n = 1;\nvoid setup() { helper(n); }\n";
        let tab = "void helper(int a) {\n}\n";
        let joined = Joined::new(&[main, tab]);
        assert_eq!(
            joined.text,
            "#include <Arduino.h>\n// caf\u{e9}\nint n = 1;\n\nvoid setup();\n\
             void helper(int a);\nvoid setup() { helper(n); }\n\nvoid helper(int a) {\n}\n\n"
        );
        for (file, text) in [(0, main), (1, tab)] {
            for (at, c) in text.char_indices() {
                let place = joined.place(file, at).unwrap();
                assert!(joined.text[place..].starts_with(c), "{file} {at}");
            }
            // The end of the file too, where one types.
            assert!(joined.place(file, text.len()).is_some());
        }
        assert_eq!(joined.place(2, 0), None);
        // Without a function.
        let joined = Joined::new(&["int a;"]);
        assert_eq!(joined.text, "#include <Arduino.h>\nint a;\n");
        assert_eq!(joined.place(0, 6), Some(27));
    }

    #[test]
    fn the_functions_a_text_defines() {
        let text = "#define F(x) { x }\n// void no() {\nconst char *s = \"void no() {\";\n\
            struct A { int in() { return 1; } };\nint b[] = { 1, 2 };\n\
            unsigned long  two(int a,\n  int b)\n{ if (a) { } }\nchar *text() { return 0; }\n\
            void A::member() {}\nnamespace n { void inner() {} }\n\
            template <class T> T any(T t) { return t; }\nstatic int own() { return 1; }\n\
            void later();\nvoid \u{e9}t\u{e9}() {}\nint broken( {\n";
        let found: Vec<&str> = functions(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(
            found,
            [
                "unsigned long  two(int a,\n  int b)",
                "char *text()",
                "void \u{e9}t\u{e9}()"
            ]
        );
    }

    #[test]
    fn a_macro_of_several_lines_is_no_function() {
        let found = |text: &str| -> Vec<String> {
            let found = functions(text).into_iter();
            found.map(|r| text[r].to_string()).collect()
        };
        let made =
            "#define BUTTON(n) \\\n  void press##n() { \\\r\n    go(n); \\\n  }\nint a() {\n}\n";
        assert_eq!(found(made), ["int a()"]);
        let log = "#define LOG(x) do { \\\n  p(x); \\\n} while (0)\nvoid setup() {\n}\n";
        assert_eq!(found(log), ["void setup()"]);
        // A default is given once: such a function gets no prototype.
        assert_eq!(
            found("void f(int n = 3) {}\nvoid g(int n) {}\n"),
            ["void g(int n)"]
        );
    }

    #[test]
    fn it_takes_little_from_what_else_runs() {
        for argument in ["-j=2", "--background-index=false"] {
            assert!(ARGUMENTS.contains(&argument), "{argument}");
        }
    }

    #[test]
    fn each_file_is_read_with_the_compilers_flags() {
        let flags = Flags {
            driver: "/avr/avr-g++".into(),
            arguments: vec!["--target=avr".into(), "-std=gnu++11".into()],
        };
        let folder = Path::new("/s");
        let files = ["s.ino.cpp", "a.h", "b.c"].map(|f| folder.join(f));
        let settings = settings(files.iter().map(PathBuf::as_path), &flags);
        let command = |k: usize| {
            let name = files[k].to_string_lossy().into_owned();
            let change = &settings["compilationDatabaseChanges"][&name];
            assert_eq!(change["workingDirectory"], "/s");
            let words = change["compilationCommand"].as_array().unwrap();
            let words: Vec<&str> = words.iter().map(|w| w.as_str().unwrap()).collect();
            assert_eq!(*words.last().unwrap(), name);
            words[..words.len() - 1].join(" ")
        };
        assert_eq!(command(0), "/avr/avr-g++ --target=avr -std=gnu++11 -x c++");
        assert_eq!(
            command(1),
            "/avr/avr-g++ --target=avr -std=gnu++11 -x c++ -include Arduino.h"
        );
        assert_eq!(command(2), "/avr/avr-g++ --target=avr -x c");
    }
}
