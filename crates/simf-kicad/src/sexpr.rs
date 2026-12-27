//! KiCad's text format: nested lists of words and quoted texts.

use crate::KicadError;

/// How deep lists may be inside one another. KiCad's own files go some ten deep.
const DEEPEST: usize = 64;

/// A list, a word or a quoted text, with its line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    pub line: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    List(Vec<Node>),
    /// A word, or a quoted text without its quotes.
    Text(String),
}

impl Node {
    /// What is in it, if it is a list.
    pub fn items(&self) -> &[Node] {
        match &self.kind {
            Kind::List(items) => items,
            Kind::Text(_) => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            Kind::Text(text) => Some(text),
            Kind::List(_) => None,
        }
    }

    /// The word a list begins with.
    pub fn name(&self) -> &str {
        self.items().first().and_then(Node::text).unwrap_or("")
    }

    /// The lists in it that begin with `name`.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.items().iter().filter(move |n| n.name() == name)
    }

    /// The first list in it that begins with `name`.
    pub fn get(&self, name: &str) -> Option<&Node> {
        self.items().iter().find(|n| n.name() == name)
    }

    /// Its text number `k`; 0 is its name.
    pub fn word(&self, k: usize) -> Option<&str> {
        self.items().get(k).and_then(Node::text)
    }

    /// The text of the list `name` in it: `(name "text")`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.get(name)?.word(1)
    }

    /// Whether `(name yes)`, `(name)` or the word `name` is in it.
    pub fn flag(&self, name: &str) -> bool {
        self.items().iter().any(|n| {
            n.text() == Some(name) || (n.name() == name && n.word(1).is_none_or(|w| w == "yes"))
        })
    }
}

/// Reads the one list that `text` is.
pub(crate) fn parse(text: &str) -> Result<Node, KicadError> {
    let bytes = text.as_bytes();
    let mut open: Vec<Node> = Vec::new();
    let (mut at, mut line) = (0, 1);
    while at < bytes.len() {
        let started = line;
        let node = match bytes[at] {
            b'\n' => {
                line += 1;
                at += 1;
                continue;
            }
            b if b.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            b'(' => {
                if open.len() == DEEPEST {
                    return Err(KicadError::at(line, "its lists are nested too deep"));
                }
                open.push(Node {
                    line,
                    kind: Kind::List(Vec::new()),
                });
                at += 1;
                continue;
            }
            b')' => {
                at += 1;
                open.pop()
                    .ok_or_else(|| KicadError::at(line, "a `)` closes nothing"))?
            }
            b'"' => {
                at += 1;
                let mut word = Vec::new();
                loop {
                    match bytes.get(at) {
                        None => return Err(KicadError::at(started, "a text has no closing quote")),
                        Some(b'"') => break,
                        Some(b'\\') => {
                            at += 1;
                            match bytes.get(at) {
                                Some(b'n') => word.push(b'\n'),
                                Some(b't') => word.push(b'\t'),
                                Some(b'r') => {}
                                Some(&b) => word.push(b),
                                None => {}
                            }
                        }
                        Some(&b) => {
                            line += usize::from(b == b'\n');
                            word.push(b);
                        }
                    }
                    at += 1;
                }
                at += 1;
                Node {
                    line: started,
                    // Only whole characters were kept or left out.
                    kind: Kind::Text(String::from_utf8_lossy(&word).into_owned()),
                }
            }
            _ => {
                let from = at;
                while at < bytes.len()
                    && !bytes[at].is_ascii_whitespace()
                    && !matches!(bytes[at], b'(' | b')' | b'"')
                {
                    at += 1;
                }
                Node {
                    line,
                    kind: Kind::Text(text[from..at].to_string()),
                }
            }
        };
        match open.last_mut().map(|n| &mut n.kind) {
            Some(Kind::List(items)) => items.push(node),
            _ if matches!(node.kind, Kind::List(_)) => return Ok(node),
            _ => break,
        }
    }
    Err(KicadError::at(
        line,
        if open.is_empty() {
            "this is not a KiCad schematic"
        } else {
            "the file ends before its lists are closed: it is cut or damaged"
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_words_and_texts_are_read_with_their_lines() {
        let node = parse("(a 1.5 \"two \\\"words\\\"\\n\"\n  (b yes)\n  (c))").unwrap();
        assert_eq!(node.name(), "a");
        assert_eq!(node.word(1), Some("1.5"));
        assert_eq!(node.word(2), Some("two \"words\"\n"));
        assert_eq!(node.get("b").unwrap().line, 2);
        assert!(node.flag("b") && node.flag("c") && !node.flag("d"));
    }

    #[test]
    fn a_damaged_text_is_an_error_at_any_length() {
        let text = "(a (b \"é \\\" (\" 1) (c \"x\ny\"))";
        assert!(parse(text).is_ok());
        for end in (0..text.len()).filter(|&k| text.is_char_boundary(k)) {
            assert!(parse(&text[..end]).is_err(), "{end}");
        }
        let error = parse(&"(".repeat(100_000)).unwrap_err().to_string();
        assert!(error.contains("nested too deep"), "{error}");
        assert!(parse(")").is_err() && parse("word").is_err());
    }
}
