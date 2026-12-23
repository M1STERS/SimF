//! What each piece of a source text is, for its colour: C and C++ (Arduino sketches),
//! Rust and TOML. It reads tokens, not grammar.

use std::ops::Range;
use std::path::Path;

/// The languages told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    /// C, C++ and Arduino sketches.
    Cpp,
    Rust,
    Toml,
    /// Anything else: shown without colours.
    Plain,
}

impl Language {
    /// The language of the file `path`, by its name.
    pub fn of(path: &Path) -> Self {
        let lower = |s: Option<&std::ffi::OsStr>| {
            s.map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
        };
        match lower(path.extension()).as_str() {
            "ino" | "cpp" | "cc" | "c" | "h" | "hpp" => return Self::Cpp,
            "rs" => return Self::Rust,
            "toml" => return Self::Toml,
            _ => {}
        }
        match lower(path.file_name()).as_str() {
            "cargo.lock" | "rust-toolchain" => Self::Toml,
            "config" if lower(path.parent().and_then(Path::file_name)) == ".cargo" => Self::Toml,
            _ => Self::Plain,
        }
    }
}

/// What a piece of text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Token {
    /// Names, operators, spaces.
    Plain,
    Keyword,
    /// A type's name, a lifetime, a key of a TOML file.
    Type,
    /// A name that is called or defined with `(`, a macro.
    Function,
    /// A string or a character.
    String,
    /// A number, `true` and `false`, a date.
    Number,
    Comment,
    /// `#include`, `#[derive(…)]`, `[package]`.
    Directive,
}

const C_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "asm",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "const_cast",
    "constexpr",
    "continue",
    "decltype",
    "default",
    "delete",
    "do",
    "dynamic_cast",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "final",
    "for",
    "friend",
    "goto",
    "if",
    "inline",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "operator",
    "override",
    "private",
    "protected",
    "public",
    "register",
    "reinterpret_cast",
    "return",
    "sizeof",
    "static",
    "static_assert",
    "static_cast",
    "struct",
    "switch",
    "template",
    "this",
    "throw",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "using",
    "virtual",
    "volatile",
    "while",
];

const C_TYPES: &[&str] = &[
    "String",
    "auto",
    "bool",
    "boolean",
    "byte",
    "char",
    "char16_t",
    "char32_t",
    "double",
    "float",
    "int",
    "int16_t",
    "int32_t",
    "int64_t",
    "int8_t",
    "intptr_t",
    "long",
    "ptrdiff_t",
    "short",
    "signed",
    "size_t",
    "ssize_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "uint8_t",
    "uintptr_t",
    "unsigned",
    "void",
    "wchar_t",
    "word",
];

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "type", "union", "unsafe", "use",
    "where", "while", "yield",
];

const RUST_TYPES: &[&str] = &[
    "bool", "char", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str", "u128", "u16",
    "u32", "u64", "u8", "usize",
];

/// The pieces of `text`, in order and touching each other from its first byte to its
/// last, and what each is.
pub fn highlight(text: &str, language: Language) -> Vec<(Range<usize>, Token)> {
    let mut lexer = Lexer {
        text,
        at: 0,
        told: 0,
        out: Vec::new(),
    };
    match language {
        Language::Cpp => lexer.cpp(),
        Language::Rust => lexer.rust(),
        Language::Toml => lexer.toml(),
        Language::Plain => {}
    }
    lexer.at = text.len();
    lexer.token(text.len(), Token::Plain);
    lexer.out
}

fn starts_name(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

struct Lexer<'a> {
    text: &'a str,
    /// The next byte to read.
    at: usize,
    /// The end of the last piece told.
    told: usize,
    out: Vec<(Range<usize>, Token)>,
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// The character `n` after the next one.
    fn after(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    /// Goes past the next character.
    fn step(&mut self) {
        self.at += self.peek().map_or(0, char::len_utf8);
    }

    /// Goes past the characters `of` says.
    fn take(&mut self, of: impl Fn(char) -> bool) {
        let rest = self.rest();
        self.at += rest.find(|c| !of(c)).unwrap_or(rest.len());
    }

    /// Goes past the first `what`, or to the end of the text without one.
    fn past(&mut self, what: &str) {
        let rest = self.rest();
        self.at += rest.find(what).map_or(rest.len(), |n| n + what.len());
    }

    /// Goes to the end of the line.
    fn line(&mut self) {
        self.take(|c| c != '\n');
    }

    /// The text from `start` to here is `token`; what was not told before it is plain.
    fn token(&mut self, start: usize, token: Token) {
        if start > self.told {
            self.out.push((self.told..start, Token::Plain));
        }
        if self.at > start {
            self.out.push((start..self.at, token));
        }
        self.told = self.at;
    }

    /// Goes past a string or a character begun by the `quote` here, `\` keeping what
    /// follows it; to the end of the line without its end, or of the text for one of
    /// `several` lines.
    fn quoted(&mut self, quote: char, several: bool) {
        self.step();
        while let Some(c) = self.peek() {
            if c == '\n' && !several {
                return;
            }
            self.step();
            if c == quote {
                return;
            }
            if c == '\\' {
                self.step();
            }
        }
    }

    /// Goes past a number: its digits and suffix, one point if a digit follows it (any
    /// point in C, which has `1.f`), and an exponent's sign.
    fn number(&mut self, c: bool) {
        let start = self.at;
        let hex = self.rest().starts_with("0x") || self.rest().starts_with("0X");
        let mut point = false;
        while let Some(next) = self.peek() {
            let digit_after = self.after(1).is_some_and(|d| d.is_ascii_digit());
            let so_far = &self.text[start..self.at];
            let goes_on = match next {
                '.' if !point => {
                    point = true;
                    c || digit_after
                }
                '\'' => c && self.after(1).is_some_and(|d| d.is_ascii_alphanumeric()),
                '+' | '-' => {
                    let mantissa = so_far.trim_end_matches(['e', 'E', 'p', 'P']);
                    let mantissa_only = |d: char| d.is_ascii_digit() || "._'".contains(d);
                    digit_after
                        && mantissa.len() + 1 == so_far.len()
                        && if hex {
                            so_far.ends_with(['p', 'P'])
                        } else {
                            mantissa.chars().all(mantissa_only)
                        }
                }
                _ => next.is_ascii_alphanumeric() || next == '_',
            };
            if !goes_on {
                return;
            }
            self.step();
        }
    }

    /// The next character after spaces and tabs is `(`: what comes before is called.
    fn called(&self) -> bool {
        self.rest().trim_start_matches([' ', '\t']).starts_with('(')
    }

    // ---- C and C++ --------------------------------------------------------------

    fn cpp(&mut self) {
        // Nothing but spaces since the line began: where a directive may be.
        let mut fresh = true;
        while let Some(c) = self.peek() {
            let start = self.at;
            let was_fresh = std::mem::replace(&mut fresh, false);
            if c == '\n' || (c.is_whitespace() && was_fresh) {
                fresh = true;
                self.step();
            } else if self.rest().starts_with("//") {
                self.line();
                while self.text[start..self.at]
                    .trim_end_matches('\r')
                    .ends_with('\\')
                    && self.peek().is_some()
                {
                    self.step();
                    self.line();
                }
                self.token(start, Token::Comment);
            } else if self.rest().starts_with("/*") {
                self.at += 2;
                self.past("*/");
                self.token(start, Token::Comment);
                fresh = was_fresh;
            } else if c == '"' || c == '\'' {
                self.quoted(c, false);
                self.token(start, Token::String);
            } else if c == '#' && was_fresh {
                self.directive();
            } else if starts_name(c) {
                self.cpp_name();
            } else if c.is_ascii_digit()
                || (c == '.' && self.after(1).is_some_and(|d| d.is_ascii_digit()))
            {
                self.number(true);
                self.token(start, Token::Number);
            } else {
                self.step();
            }
        }
    }

    /// `#` and its word; for `#include`, the `<file>` after it.
    fn directive(&mut self) {
        let start = self.at;
        self.step();
        self.take(|c| c == ' ' || c == '\t');
        let word = self.at;
        self.take(in_name);
        let include = &self.text[word..self.at] == "include";
        self.token(start, Token::Directive);
        self.take(|c| c == ' ' || c == '\t');
        if include && self.peek() == Some('<') {
            let start = self.at;
            self.take(|c| c != '>' && c != '\n');
            if self.peek() == Some('>') {
                self.step();
            }
            self.token(start, Token::String);
        }
    }

    fn cpp_name(&mut self) {
        let start = self.at;
        self.take(in_name);
        let word = &self.text[start..self.at];
        let quote = self.peek().filter(|&q| q == '"' || q == '\'');
        match (word, quote) {
            ("R" | "LR" | "uR" | "UR" | "u8R", Some('"')) => {
                self.cpp_raw();
                self.token(start, Token::String);
                return;
            }
            ("L" | "u" | "U" | "u8", Some(quote)) => {
                self.quoted(quote, false);
                self.token(start, Token::String);
                return;
            }
            _ => {}
        }
        let token = if matches!(word, "true" | "false" | "nullptr" | "NULL") {
            Token::Number
        } else if C_KEYWORDS.contains(&word) {
            Token::Keyword
        } else if C_TYPES.contains(&word) {
            Token::Type
        } else if self.called() {
            Token::Function
        } else {
            return;
        };
        self.token(start, token);
    }

    /// Goes past `"mark( … )mark"`, or a common string if it is not one.
    fn cpp_raw(&mut self) {
        let rest = &self.rest()[1..];
        let mark = rest
            .find(|c: char| c == '(' || c == ')' || c == '\\' || c == '"' || c.is_whitespace())
            .filter(|&n| n <= 16 && rest[n..].starts_with('('));
        match mark {
            Some(n) => {
                let end = format!("){}\"", &rest[..n]);
                self.at += n + 2;
                self.past(&end);
            }
            None => self.quoted('"', false),
        }
    }

    // ---- Rust -------------------------------------------------------------------

    fn rust(&mut self) {
        // Whether the last word was `fn`: the next is what it defines.
        let mut defines = false;
        while let Some(c) = self.peek() {
            let start = self.at;
            if self.rust_comment() {
                self.token(start, Token::Comment);
            } else if self.rust_string() {
                self.token(start, Token::String);
            } else if c == '\'' {
                self.step();
                if self.peek().is_some_and(starts_name) {
                    self.take(in_name);
                    self.token(start, Token::Type);
                }
            } else if c == '#'
                && matches!(
                    (self.after(1), self.after(2)),
                    (Some('['), _) | (Some('!'), Some('['))
                )
            {
                self.attribute();
            } else if starts_name(c) {
                self.take(in_name);
                let word = &self.text[start..self.at];
                if word == "r" && self.peek() == Some('#') && self.after(1).is_some_and(starts_name)
                {
                    self.step();
                    self.take(in_name);
                    defines = false;
                    continue;
                }
                let defined = std::mem::replace(&mut defines, word == "fn");
                if let Some(token) = self.rust_word(word, defined) {
                    self.token(start, token);
                }
            } else if c.is_ascii_digit() {
                self.number(false);
                self.token(start, Token::Number);
            } else {
                self.step();
            }
        }
    }

    /// What the name `word`, just read, is; goes past a macro's `!`.
    fn rust_word(&mut self, word: &str, defined: bool) -> Option<Token> {
        let macro_call = self.peek() == Some('!') && self.after(1) != Some('=');
        // `Pin`, `T`, but not a constant's `LED`.
        let type_name = word.starts_with(char::is_uppercase)
            && (word.chars().count() == 1 || word.contains(char::is_lowercase));
        if matches!(word, "true" | "false") {
            Some(Token::Number)
        } else if RUST_KEYWORDS.contains(&word) {
            Some(Token::Keyword)
        } else if defined {
            Some(Token::Function)
        } else if macro_call {
            self.step();
            Some(Token::Function)
        } else if RUST_TYPES.contains(&word) || type_name {
            Some(Token::Type)
        } else if self.called() {
            Some(Token::Function)
        } else {
            None
        }
    }

    /// Goes past a comment here, if there is one; `/* */` nest.
    fn rust_comment(&mut self) -> bool {
        if self.rest().starts_with("//") {
            self.line();
            return true;
        }
        if !self.rest().starts_with("/*") {
            return false;
        }
        let mut depth = 0;
        while self.peek().is_some() {
            if self.rest().starts_with("/*") {
                depth += 1;
                self.at += 2;
            } else if self.rest().starts_with("*/") {
                depth -= 1;
                self.at += 2;
                if depth == 0 {
                    break;
                }
            } else {
                self.step();
            }
        }
        true
    }

    /// Goes past a string or a character here, if there is one.
    fn rust_string(&mut self) -> bool {
        let rest = self.rest();
        // `b'x'`, `'x'`, `'\n'`, but not `'a` alone: a lifetime.
        let character = rest.strip_prefix('b').unwrap_or(rest);
        if let Some(inside) = character.strip_prefix('\'') {
            let mut chars = inside.chars();
            let is_one = match chars.next() {
                Some('\\') => true,
                Some('\n') | None => false,
                Some(_) => chars.next() == Some('\''),
            };
            if is_one {
                self.at += rest.len() - character.len();
                self.quoted('\'', false);
                return true;
            }
            return false;
        }
        let common = rest.strip_prefix(['b', 'c']).unwrap_or(rest);
        if common.starts_with('"') {
            self.at += rest.len() - common.len();
            self.quoted('"', true);
            return true;
        }
        let Some(raw) = common.strip_prefix('r') else {
            return false;
        };
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        if !raw[hashes..].starts_with('"') {
            return false;
        }
        self.at += rest.len() - raw.len() + hashes + 1;
        self.past(&format!("\"{}", "#".repeat(hashes)));
        true
    }

    /// `#[ … ]` or `#![ … ]`: a directive, but for the strings and comments in it.
    fn attribute(&mut self) {
        let mut start = self.at;
        let mut depth = 0;
        while let Some(c) = self.peek() {
            let here = self.at;
            let inside = if self.rust_comment() {
                Some(Token::Comment)
            } else if self.rust_string() {
                Some(Token::String)
            } else {
                None
            };
            if let Some(token) = inside {
                let end = std::mem::replace(&mut self.at, here);
                self.token(start, Token::Directive);
                self.at = end;
                self.token(here, token);
                start = end;
                continue;
            }
            if starts_name(c) {
                self.take(in_name);
                continue;
            }
            self.step();
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        self.token(start, Token::Directive);
    }

    // ---- TOML -------------------------------------------------------------------

    fn toml(&mut self) {
        // The brackets open around here, `{` or `[`.
        let mut open: Vec<char> = Vec::new();
        let mut key = true;
        // Nothing but spaces since the line began.
        let mut fresh = true;
        while let Some(c) = self.peek() {
            let start = self.at;
            let was_fresh = std::mem::replace(&mut fresh, false);
            match c {
                '\n' => {
                    self.step();
                    fresh = open.is_empty();
                    key |= fresh;
                }
                '#' => {
                    self.line();
                    self.token(start, Token::Comment);
                }
                '"' | '\'' => {
                    self.toml_string(c);
                    self.token(start, Token::String);
                }
                '[' if was_fresh => {
                    self.table();
                    self.token(start, Token::Directive);
                }
                '[' | '{' => {
                    self.step();
                    open.push(c);
                    key = c == '{';
                }
                ']' | '}' => {
                    self.step();
                    open.pop();
                    key = false;
                }
                ',' => {
                    self.step();
                    key = open.last() == Some(&'{');
                }
                '=' => {
                    self.step();
                    key = false;
                }
                _ if c.is_whitespace() => {
                    self.step();
                    fresh = was_fresh;
                }
                _ if key && (in_name(c) || c == '-') => {
                    self.take(|c| in_name(c) || c == '-' || c == '.');
                    self.token(start, Token::Type);
                }
                _ if in_name(c) || c == '+' || c == '-' => {
                    self.take(|c| in_name(c) || "+-.:".contains(c));
                    let word = self.text[start..self.at].trim_start_matches(['+', '-']);
                    if word.starts_with(|c: char| c.is_ascii_digit())
                        || matches!(word, "true" | "false" | "inf" | "nan")
                    {
                        self.token(start, Token::Number);
                    }
                }
                _ => self.step(),
            }
        }
    }

    fn toml_string(&mut self, quote: char) {
        let three = if quote == '"' { "\"\"\"" } else { "'''" };
        if self.rest().starts_with(three) {
            self.at += 3;
            while self.peek().is_some() && !self.rest().starts_with(three) {
                if quote == '"' && self.peek() == Some('\\') {
                    self.step();
                }
                self.step();
            }
            self.at += if self.peek().is_some() { 3 } else { 0 };
        } else if quote == '"' {
            self.quoted('"', false);
        } else {
            self.step();
            self.take(|c| c != '\'' && c != '\n');
            if self.peek() == Some('\'') {
                self.step();
            }
        }
    }

    /// Goes past `[a.b]` or `[[a]]`, to the end of the line without its end.
    fn table(&mut self) {
        while let Some(c) = self.peek() {
            match c {
                '\n' => return,
                '"' | '\'' => self.toml_string(c),
                ']' => {
                    self.take(|c| c == ']');
                    return;
                }
                _ => self.step(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Language::{Cpp, Rust, Toml};
    use Token::*;

    /// What each piece of `text` that is not plain is.
    fn tokens(text: &str, language: Language) -> Vec<(&str, Token)> {
        highlight(text, language)
            .into_iter()
            .filter(|(_, t)| *t != Plain)
            .map(|(r, t)| (&text[r], t))
            .collect()
    }

    #[test]
    fn a_files_language_is_its_names() {
        for (name, language) in [
            ("a/blink.ino", Cpp),
            ("pins.H", Cpp),
            ("x.hpp", Cpp),
            ("x.c", Cpp),
            ("src/main.rs", Rust),
            ("Cargo.toml", Toml),
            (".cargo/config", Toml),
            ("rust-toolchain", Toml),
            ("Cargo.lock", Toml),
            ("start.s", Language::Plain),
            ("link.x", Language::Plain),
            ("README", Language::Plain),
        ] {
            assert_eq!(Language::of(Path::new(name)), language, "{name}");
        }
    }

    #[test]
    fn a_sketch() {
        assert_eq!(
            tokens(
                "const int LED = 9; // the pin\nvoid setup() { pinMode(LED, OUTPUT); }",
                Cpp
            ),
            [
                ("const", Keyword),
                ("int", Type),
                ("9", Number),
                ("// the pin", Comment),
                ("void", Type),
                ("setup", Function),
                ("pinMode", Function),
            ]
        );
    }

    #[test]
    fn c_comments_strings_and_characters() {
        assert_eq!(
            tokens(r#"/* a "b */ "c // \" d" '\'' '"' x"#, Cpp),
            [
                ("/* a \"b */", Comment),
                (r#""c // \" d""#, String),
                (r"'\''", String),
                ("'\"'", String),
            ]
        );
        // A comment goes on after a `\`; a string without its end stops at the line's.
        assert_eq!(
            tokens("// a \\\nb\nint", Cpp),
            [("// a \\\nb", Comment), ("int", Type)]
        );
        assert_eq!(
            tokens("\"abc\nint", Cpp),
            [("\"abc", String), ("int", Type)]
        );
        assert_eq!(tokens("/* a", Cpp), [("/* a", Comment)]);
        // C comments do not nest.
        assert_eq!(
            tokens("/* /* */ int", Cpp),
            [("/* /* */", Comment), ("int", Type)]
        );
    }

    #[test]
    fn c_raw_strings() {
        assert_eq!(
            tokens("R\"(a \" b)\" int", Cpp),
            [("R\"(a \" b)\"", String), ("int", Type)]
        );
        assert_eq!(
            tokens("u8R\"x(a )\" b)x\" int", Cpp),
            [("u8R\"x(a )\" b)x\"", String), ("int", Type)]
        );
        // An `R` that ends a name begins no raw string.
        assert_eq!(tokens("FOR\"(a\" )", Cpp), [("\"(a\"", String)]);
    }

    #[test]
    fn c_numbers() {
        for n in [
            "0x1F",
            "0b1010",
            "1'000'000",
            "3.14f",
            "1e-3",
            "10UL",
            ".5",
            "0x1p-3",
        ] {
            assert_eq!(tokens(&format!("a={n};"), Cpp), [(n, Number)], "{n}");
        }
        assert_eq!(tokens("a1 = b-2", Cpp), [("2", Number)]);
        assert_eq!(tokens("true", Cpp), [("true", Number)]);
    }

    #[test]
    fn c_directives() {
        assert_eq!(
            tokens(
                "#include <EEPROM.h> // x\n  # define A(b) 1\n#include \"a.h\"",
                Cpp
            ),
            [
                ("#include", Directive),
                ("<EEPROM.h>", String),
                ("// x", Comment),
                ("# define", Directive),
                ("A", Function),
                ("1", Number),
                ("#include", Directive),
                ("\"a.h\"", String),
            ]
        );
        // Not at the start of a line: no directive. `<` outside #include: an operator.
        assert_eq!(tokens("a # b", Cpp), []);
        assert_eq!(tokens("a <b> c", Cpp), []);
    }

    #[test]
    fn a_rust_program() {
        assert_eq!(
            tokens(
                "#[main]\nfn main() -> ! { let mut x: u32 = Pin::new(5); println!(\"{x}\"); }",
                Rust
            ),
            [
                ("#[main]", Directive),
                ("fn", Keyword),
                ("main", Function),
                ("let", Keyword),
                ("mut", Keyword),
                ("u32", Type),
                ("Pin", Type),
                ("new", Function),
                ("5", Number),
                ("println!", Function),
                ("\"{x}\"", String),
            ]
        );
    }

    #[test]
    fn rust_comments_nest() {
        assert_eq!(
            tokens("/* a /* b */ c */ fn /// d\n//! e", Rust),
            [
                ("/* a /* b */ c */", Comment),
                ("fn", Keyword),
                ("/// d", Comment),
                ("//! e", Comment),
            ]
        );
        assert_eq!(tokens("/* /* */ fn", Rust), [("/* /* */ fn", Comment)]);
        // A comment of Rust ends with its line, a `\` or not.
        assert_eq!(
            tokens("// a \\\nfn", Rust),
            [("// a \\", Comment), ("fn", Keyword)]
        );
    }

    #[test]
    fn rust_strings_and_characters() {
        assert_eq!(
            tokens(
                "\"a\nb\" b\"c\" c\"d\" r\"\\\" r#\"e \" f\"# br##\"g \"# h\"## fn",
                Rust
            ),
            [
                ("\"a\nb\"", String),
                ("b\"c\"", String),
                ("c\"d\"", String),
                ("r\"\\\"", String),
                ("r#\"e \" f\"#", String),
                ("br##\"g \"# h\"##", String),
                ("fn", Keyword),
            ]
        );
        assert_eq!(
            tokens(r"'a' '\'' '\u{1F600}' 'ñ' b'x' '(' fn", Rust),
            [
                ("'a'", String),
                (r"'\''", String),
                (r"'\u{1F600}'", String),
                ("'ñ'", String),
                ("b'x'", String),
                ("'('", String),
                ("fn", Keyword),
            ]
        );
    }

    #[test]
    fn a_rust_lifetime_is_not_a_character() {
        assert_eq!(
            tokens(
                "fn f<'a>(x: &'a str) -> &'static str { 'l: loop { break 'l } }",
                Rust
            ),
            [
                ("fn", Keyword),
                ("f", Function),
                ("'a", Type),
                ("'a", Type),
                ("str", Type),
                ("'static", Type),
                ("str", Type),
                ("'l", Type),
                ("loop", Keyword),
                ("break", Keyword),
                ("'l", Type),
            ]
        );
        assert_eq!(tokens("r#type", Rust), []);
    }

    #[test]
    fn rust_numbers_and_ranges() {
        for n in ["0xFF_u8", "1_000", "1.5e-3", "2.0_f32", "0b11", "7"] {
            assert_eq!(tokens(&format!("x={n};"), Rust), [(n, Number)], "{n}");
        }
        assert_eq!(tokens("0..10", Rust), [("0", Number), ("10", Number)]);
        assert_eq!(
            tokens("1.max(2)", Rust),
            [("1", Number), ("max", Function), ("2", Number)]
        );
    }

    #[test]
    fn rust_attributes_hold_strings_and_brackets() {
        assert_eq!(
            tokens("#![a(b = \"]\", c[1])] fn", Rust),
            [
                ("#![a(b = ", Directive),
                ("\"]\"", String),
                (", c[1])]", Directive),
                ("fn", Keyword),
            ]
        );
    }

    #[test]
    fn a_manifest() {
        assert_eq!(
            tokens(
                "[package] # it\nname = \"fw\"\na.b-c = { v = '1', w = true }\n[[bin]]\nx = [1, 2.5]",
                Toml
            ),
            [
                ("[package]", Directive),
                ("# it", Comment),
                ("name", Type),
                ("\"fw\"", String),
                ("a.b-c", Type),
                ("v", Type),
                ("'1'", String),
                ("w", Type),
                ("true", Number),
                ("[[bin]]", Directive),
                ("x", Type),
                ("1", Number),
                ("2.5", Number),
            ]
        );
        assert_eq!(
            tokens("a = \"\"\"x\n# y \"z\"\n\"\"\" # c\nb = '''\n[t]'''", Toml),
            [
                ("a", Type),
                ("\"\"\"x\n# y \"z\"\n\"\"\"", String),
                ("# c", Comment),
                ("b", Type),
                ("'''\n[t]'''", String),
            ]
        );
        assert_eq!(
            tokens("d = 2026-12-23T10:00:00Z", Toml),
            [("d", Type), ("2026-12-23T10:00:00Z", Number)]
        );
        // An array over several lines: its lines are values, not tables.
        assert_eq!(
            tokens("a = [\n  [1],\n]\n[t]", Toml),
            [("a", Type), ("1", Number), ("[t]", Directive)]
        );
    }

    /// Any text at all: the pieces cover it, in order, none empty, each on letters'
    /// boundaries.
    #[test]
    fn the_pieces_cover_any_text() {
        let bits = [
            "\"", "'", "/", "*", "/*", "*/", "//", "\\", "\n", "\r", "#", "[", "]", "R\"", "(",
            ")", "r#", "b'", "u8", "ñ", "😀", "a", "0", "0x", ".", "e", "-", "'a", "=", "\"\"\"",
            "'''", " ", "<", "include", "fn", "\0",
        ];
        // A small generator of its own, so that a failure comes back the same.
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut random = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..20_000 {
            let text: std::string::String =
                (0..random(14)).map(|_| bits[random(bits.len())]).collect();
            for language in [Cpp, Rust, Toml, Language::Plain] {
                let mut at = 0;
                for (range, _) in highlight(&text, language) {
                    assert_eq!(range.start, at, "{text:?} {language:?}");
                    assert!(range.end > at, "{text:?} {language:?}");
                    assert!(text.is_char_boundary(range.end), "{text:?} {language:?}");
                    at = range.end;
                }
                assert_eq!(at, text.len(), "{text:?} {language:?}");
            }
        }
    }
}
