//! Completion as the editor sees it: when to offer names, which of those a language
//! server gave fit what is typed, and what accepting one writes.

use std::collections::HashSet;
use std::ops::Range;

use super::edit::{Edit, replace};
use super::highlight::{Language, Token, highlight};
use super::lsp::Item;

/// The most that are offered.
const MOST: usize = 100;

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The part of a name before the byte `at` of `text`: empty, there, if there is none.
pub fn typed(text: &str, at: usize) -> Range<usize> {
    let before = &text[..at];
    at - before.len() + before.trim_end_matches(in_name).len()..at
}

/// The name around the byte `at` of `text`.
pub fn name_at(text: &str, at: usize) -> Option<Range<usize>> {
    let start = typed(text, at).start;
    let after = &text[at..];
    let end = at + after.len() - after.trim_start_matches(in_name).len();
    let first = text[start..end].chars().next()?;
    (!first.is_numeric()).then_some(start..end)
}

/// Whether the byte `at` of `text` is code, not in a comment or a string.
pub fn is_code(text: &str, language: Language, at: usize) -> bool {
    code_at(&highlight(text, language), at)
}

/// The same, of a text whose parts are `tokens`.
fn code_at(tokens: &[(Range<usize>, Token)], at: usize) -> bool {
    let k = tokens.partition_point(|(range, _)| range.end <= at);
    tokens.get(k).is_none_or(|(range, token)| {
        range.start > at || !matches!(token, Token::Comment | Token::String)
    })
}

/// Whether names are offered by themselves when `text` was just typed up to the byte
/// `at`: in a name, or after `.`, `->` or `::`.
pub fn opens(text: &str, language: Language, at: usize) -> bool {
    if !matches!(language, Language::Cpp | Language::Rust) || at == 0 {
        return false;
    }
    let typed = typed(text, at);
    let before = &text[..typed.start];
    let wanted = match text[typed].chars().next() {
        Some(first) => !first.is_numeric(),
        None if before.ends_with('.') => {
            // Not after a number's point, nor in a range (`0..`).
            let owner = before.trim_end_matches('.');
            let digits = owner.trim_end_matches(in_name).len();
            before.len() - owner.len() == 1
                && !owner[digits..].starts_with(|c: char| c.is_numeric())
        }
        None => before.ends_with("->") && language == Language::Cpp || before.ends_with("::"),
    };
    wanted && is_code(text, language, at - 1)
}

/// The `items` that fit the name `typed`, by their numbers, the best first. Empty when
/// there is nothing to complete: none fits, or the one there is typed whole and has no
/// brackets to write.
pub fn fitting(items: &[Item], typed: &str) -> Vec<usize> {
    let typed = typed.to_lowercase();
    let rank = |item: &Item| {
        let name = item.insert.to_lowercase();
        let far = match name.starts_with(&typed) {
            true if name == typed => 0,
            true => 1,
            false => 2,
        };
        // A library's own names, unless asked for.
        let own = item.insert.starts_with('_') && !typed.starts_with('_');
        name.contains(&typed).then_some((far, own))
    };
    let mut fit: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| !i.insert.is_empty())
        .filter_map(|(k, i)| Some((rank(i)?, &i.sort, &i.label, k)))
        .collect();
    fit.sort();
    // Of those shown and written alike, one.
    let mut there = HashSet::new();
    fit.retain(|f| there.insert((&items[f.3].label, &items[f.3].insert)));
    fit.truncate(MOST);
    let fit: Vec<usize> = fit.into_iter().map(|f| f.3).collect();
    let whole = |k: &usize| items[*k].insert.to_lowercase() == typed && items[*k].call.is_empty();
    if fit.iter().all(whole) {
        return Vec::new();
    }
    fit
}

/// Where `typed` is in `label`, to show it; capitals and small letters are the same.
pub fn hit(label: &str, typed: &str) -> Option<Range<usize>> {
    let typed = typed.to_ascii_lowercase();
    let start = label.to_ascii_lowercase().find(&typed)?;
    Some(start..start + typed.len())
}

/// The brackets that accepting a name wrote around the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    /// The byte the opening one is at. The cursor stays after it, so nothing moves it.
    open: usize,
    /// How much of the text there is from the closing one on: that stays as one types.
    after: usize,
}

impl Call {
    /// Whether the cursor, at the byte `at` of `text`, is still between them, on their
    /// line.
    pub fn holds(self, text: &str, at: usize) -> bool {
        let close = text.len().checked_sub(self.after);
        let inside = close.and_then(|close| text.get(self.open + 1..close));
        at > self.open
            && close.is_some_and(|close| at <= close)
            && inside.is_some_and(|i| !i.contains('\n'))
            && text[text.len() - self.after..].starts_with([')', ']', '>'])
    }

    /// Whether `bracket`, typed at the byte `at` of `text`, is the closing one that is
    /// there: the cursor is before it, and no other is open between them.
    pub fn closes(self, text: &str, language: Language, at: usize, bracket: char) -> bool {
        let open = match bracket {
            ')' => '(',
            ']' => '[',
            _ => '<',
        };
        if text.len() - at != self.after || !text[at..].starts_with(bracket) {
            return false;
        }
        let tokens = highlight(text, language);
        let mut depth = 0;
        for (k, c) in text[self.open + 1..at].char_indices() {
            if (c == open || c == bracket) && code_at(&tokens, self.open + 1 + k) {
                depth += if c == open { 1 } else { -1 };
            }
        }
        depth <= 0
    }
}

/// `text` with the name before the byte `at` completed to `item`, in place of it and of
/// `item.after` UTF-16 units after it, on its line. Brackets that are there already are
/// not written again. And those written around the cursor.
pub fn accept(text: &str, at: usize, item: &Item) -> (Edit, Option<Call>) {
    let mut units = 0;
    let line = text[at..].split(['\r', '\n']).next().unwrap_or_default();
    let gone = line.chars().take_while(|c| {
        units += c.len_utf16();
        units <= item.after
    });
    let end = at + gone.map(char::len_utf8).sum::<usize>();
    let next = text[end..].chars().next();
    let there = next
        .filter(|c| "([<".contains(*c))
        .and_then(|c| item.call.find(c));
    let call = &item.call[..there.unwrap_or(item.call.len())];
    let inside = call.len().saturating_sub(item.call.len() - item.inside);
    let written = format!("{}{call}", item.insert);
    let mut edit = replace(text, typed(text, at).start..end, &written);
    let cursor = edit.selection.end - inside;
    edit.selection = cursor..cursor;
    let call = (inside > 0).then(|| Call {
        open: cursor - 1,
        after: edit.text.len() - cursor,
    });
    (edit, call)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end_opens(text: &str, language: Language) -> bool {
        opens(text, language, text.len())
    }

    #[test]
    fn names_are_offered_in_names_and_after_members() {
        for text in [
            "Ser",
            "Serial.",
            "p->",
            "std::",
            "x = a.b",
            "  _",
            "caf\u{e9}",
        ] {
            assert!(end_opens(text, Language::Cpp), "{text}");
        }
        for text in ["led.", "Level::", "le", "&mut l"] {
            assert!(end_opens(text, Language::Rust), "{text}");
        }
        for text in [
            "",
            " ",
            "3",
            "3.",
            "12.5",
            "0x1f",
            "a(",
            "a;",
            "a:",
            "a>",
            "// Ser",
            "/* Serial.",
            "\"Ser",
            "'S",
        ] {
            assert!(!end_opens(text, Language::Cpp), "{text}");
        }
        for text in ["0..", "a..", "for i in 0..", "->", "fn f() ->", "// led."] {
            assert!(!end_opens(text, Language::Rust), "{text}");
        }
        assert!(!end_opens("esp", Language::Toml));
        // A name with a number in it is one; after a comment is code again.
        assert!(end_opens("led2.", Language::Rust));
        assert!(end_opens("/* x */ Ser", Language::Cpp));
    }

    fn items(names: &[(&str, &str)]) -> Vec<Item> {
        let item = |(insert, sort): &(&str, &str)| Item {
            label: format!("{insert}()"),
            insert: insert.to_string(),
            sort: sort.to_string(),
            ..Item::default()
        };
        names.iter().map(item).collect()
    }

    #[test]
    fn those_that_start_as_typed_come_first() {
        let all = items(&[
            ("_begin", "0"),
            ("availableForWrite", "5"),
            ("write", "4"),
            ("WriteAll", "3"),
            ("read", "1"),
            ("write", "4"),
        ]);
        assert_eq!(fitting(&all, "wr"), [3, 2, 1]);
        // In the server's order, a library's own names last.
        assert_eq!(fitting(&all, ""), [4, 3, 2, 1, 0]);
        assert_eq!(fitting(&all, "_b"), [0]);
        assert!(fitting(&all, "zz").is_empty());
        // Typed whole, there is nothing to add.
        assert!(fitting(&all, "read").is_empty());
        assert_eq!(fitting(&all, "write"), [2, 3, 1]);
        // But for its brackets.
        let mut call = items(&[("read", "1")]);
        call[0].call = "()".into();
        assert_eq!(fitting(&call, "read"), [0]);
        // Two that are shown and written alike are one, whatever stands between them.
        let mut all = items(&[("write", "1"), ("wrap", "2"), ("write", "3")]);
        all[2].detail = "[2 overloads]".into();
        assert_eq!(fitting(&all, "wr"), [0, 1]);
    }

    /// `text` with the name at its `|` completed to an item, and `|` where the cursor is.
    fn accepted(text: &str, (insert, call, inside): (&str, &str, usize), after: usize) -> String {
        let at = text.find('|').unwrap();
        let item = Item {
            insert: insert.into(),
            call: call.into(),
            inside,
            after,
            ..Item::default()
        };
        let (edit, _) = accept(&text.replace('|', ""), at, &item);
        let Edit {
            mut text,
            selection,
        } = edit;
        assert!(selection.is_empty());
        text.insert(selection.start, '|');
        text
    }

    #[test]
    fn accepting_writes_the_rest_of_the_name() {
        let name = |insert| (insert, "", 0);
        assert_eq!(
            accepted("caf\u{e9}.wr|; x", name("WriteAll"), 0),
            "caf\u{e9}.WriteAll|; x"
        );
        assert_eq!(accepted("a.|", name("b"), 0), "a.b|");
        // What follows, as far as the server says; the text may be shorter by now.
        let text = "a.t|\u{1F600}\u{e9}g x";
        assert_eq!(accepted(text, name("to"), 3), "a.to|g x");
        assert_eq!(accepted("a.t|", name("to"), 3), "a.to|");
    }

    #[test]
    fn accepting_writes_a_functions_parentheses() {
        assert_eq!(accepted("a.p|;", ("put", "()", 1), 0), "a.put(|);");
        assert_eq!(accepted("a.g|;", ("get", "()", 0), 0), "a.get()|;");
        assert_eq!(accepted("co|", ("conv", "<>()", 3), 0), "conv<|>()");
        // Not twice.
        assert_eq!(accepted("a.p|(1)", ("put", "()", 1), 0), "a.put|(1)");
        assert_eq!(accepted("a.pux|(1)", ("put", "()", 1), 0), "a.put|(1)");
        assert_eq!(accepted("co|(1)", ("conv", "<>()", 3), 0), "conv<|>(1)");
        assert_eq!(accepted("co|<a>(1)", ("conv", "<>()", 3), 0), "conv|<a>(1)");
        // One that closes what is around the name is another's.
        assert_eq!(accepted("f(a.p|)", ("put", "()", 1), 0), "f(a.put(|))");
        assert_eq!(accepted("a.p| (1)", ("put", "()", 1), 0), "a.put(|) (1)");
    }

    /// The brackets that accepting `put` writes at the `|` of `text`; then those of a text
    /// with its cursor at `|`.
    fn call(text: &str) -> Call {
        let (text, at) = cursor(text);
        let item = Item {
            insert: "put".into(),
            call: "()".into(),
            inside: 1,
            ..Item::default()
        };
        accept(&text, at, &item).1.unwrap()
    }

    fn cursor(text: &str) -> (String, usize) {
        (text.replace('|', ""), text.find('|').unwrap())
    }

    #[test]
    fn a_calls_brackets_are_remembered_while_the_cursor_is_between_them() {
        let call = call("a.p|;\nb)");
        let holds = |text: &str| {
            let (text, at) = cursor(text);
            call.holds(&text, at)
        };
        assert!(holds("a.put(|);\nb)"));
        assert!(holds("a.put(\u{e9}|\u{e9});\nb)"));
        assert!(holds("a.put(|x);\nb)"));
        assert!(!holds("a.put|(x);\nb)"));
        assert!(!holds("a.put(x)|;\nb)"));
        assert!(!holds("a.put(x);\n|b)"));
        assert!(!holds("a.put(\n|);\nb)"));
        assert!(!holds("a.put(|); \nb)"), "what follows changed");
        assert!(!holds("|"));
        assert!(!holds("a.put\u{e9}|\u{e9}\u{e9}\u{e9}\u{e9}"));
    }

    #[test]
    fn a_bracket_typed_is_the_one_there_unless_another_is_open() {
        let done = |before: &str, text: &str, bracket| {
            let (text, at) = cursor(text);
            call(before).closes(&text, Language::Cpp, at, bracket)
        };
        assert!(done("a.p|", "a.put(1|)", ')'));
        assert!(done("a.p|", "a.put(f()|)", ')'));
        assert!(!done("a.p|", "a.put(f(|)", ')'));
        assert!(!done("a.p|", "a.put(|1)", ')'));
        assert!(!done("a.p|", "a.put(1|)", ']'));
        assert!(done("a.p|", "a.put(\"(\", '('|)", ')'));
        // What is open around the call is not its own.
        assert!(done("foo(a.p|,\n b);", "foo(a.put(x|),\n b);", ')'));
        let call = Call { open: 11, after: 4 };
        let (text, at) = cursor("a < b, conv<int|>();");
        assert!(call.closes(&text, Language::Cpp, at, '>'));
    }

    #[test]
    fn the_name_under_the_pointer() {
        let text = "x = caf\u{e9}_2(10);";
        let name = |at| name_at(text, at).map(|r| &text[r]);
        assert_eq!(name(4), Some("caf\u{e9}_2"));
        assert_eq!(name(11), Some("caf\u{e9}_2"));
        assert_eq!(name(14), None);
        assert_eq!(name(2), None);
        assert_eq!(name(text.len()), None);
        assert!(!is_code("a /* b */ c", Language::Cpp, 5));
        assert!(is_code("a /* b */ c", Language::Cpp, 10));
    }

    #[test]
    fn what_is_typed_is_found_in_a_label() {
        assert_eq!(hit("println(int)", "PRINT"), Some(0..5));
        assert_eq!(hit("\u{e9}Write", "wr"), Some(2..4));
        assert_eq!(hit("write", "x"), None);
    }
}
