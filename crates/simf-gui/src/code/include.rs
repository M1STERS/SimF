//! The `#include` lines that using a library needs.

use super::highlight::{Language, Token, highlight};

/// The header that `line` includes, if it is an `#include` line.
fn included(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('#')?.trim_start();
    let rest = rest.strip_prefix("include")?.trim_start();
    let close = match rest.chars().next()? {
        '<' => '>',
        '"' => '"',
        _ => return None,
    };
    rest[1..].split_once(close).map(|(header, _)| header)
}

/// The `#include` lines of the `headers` that the C++ text `text` does not include, in
/// their order; empty if it includes them all. One in a comment does not count.
pub fn missing(text: &str, headers: &[String]) -> String {
    let comments: Vec<_> = highlight(text, Language::Cpp)
        .into_iter()
        .filter(|(_, token)| *token == Token::Comment)
        .map(|(range, _)| range)
        .collect();
    let mut start = 0;
    let mut there = Vec::new();
    for line in text.split_inclusive('\n') {
        if !comments.iter().any(|c| c.contains(&start)) {
            there.extend(included(line));
        }
        start += line.len();
    }
    headers
        .iter()
        .filter(|h| !there.contains(&h.as_str()))
        .map(|h| format!("#include <{h}>\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, headers: &[&str]) -> String {
        let headers: Vec<String> = headers.iter().map(|h| h.to_string()).collect();
        missing(text, &headers)
    }

    #[test]
    fn only_the_headers_not_included_yet() {
        assert_eq!(
            lines("void setup() {}\n", &["Servo.h", "B.h"]),
            "#include <Servo.h>\n#include <B.h>\n"
        );
        let text = "  #  include \"Servo.h\" // it\n#include<B.h>\n";
        assert_eq!(lines(text, &["Servo.h", "B.h"]), "");
        assert_eq!(lines(text, &["Servo.h", "C.h"]), "#include <C.h>\n");
        // Another whose name only starts the same.
        assert_eq!(
            lines("#include <Servo.hpp>\n", &["Servo.h"]),
            "#include <Servo.h>\n"
        );
    }

    #[test]
    fn one_in_a_comment_is_not_included() {
        for text in [
            "// #include <Servo.h>\n",
            "/*\n#include <Servo.h>\n*/\n",
            "#define include <Servo.h>\n",
        ] {
            assert_eq!(lines(text, &["Servo.h"]), "#include <Servo.h>\n", "{text}");
        }
    }
}
