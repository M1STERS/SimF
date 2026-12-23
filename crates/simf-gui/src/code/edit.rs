//! What the editor's keys do to lines: indent, unindent, a new line, a comment. Each
//! takes a text and the selected bytes, and gives the text and the selection after.

use std::ops::Range;

use super::highlight::Language;

/// A text and what is selected in it, after an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    pub selection: Range<usize>,
}

/// One replacement: at the byte `at`, `removed` bytes become `inserted`.
struct Change {
    at: usize,
    removed: usize,
    inserted: String,
}

/// `text` with `changes` made (in order, apart from each other), and where `selection`
/// is then. A selection's start stays before what is put in at it; a cursor alone, and
/// a selection's end, go after it.
fn apply(text: &str, selection: Range<usize>, changes: &[Change]) -> Edit {
    let mut out = String::with_capacity(text.len() + 4 * changes.len());
    let mut from = 0;
    for c in changes {
        out.push_str(&text[from..c.at]);
        out.push_str(&c.inserted);
        from = c.at + c.removed;
    }
    out.push_str(&text[from..]);
    let moved = |position: usize, stays: bool| {
        let mut now = position;
        for c in changes {
            if position < c.at || (position == c.at && stays) {
                break;
            }
            now -= c.removed.min(position - c.at);
            now += c.inserted.len();
        }
        now
    };
    let start = moved(selection.start, !selection.is_empty());
    Edit {
        text: out,
        selection: start..moved(selection.end, false).max(start),
    }
}

/// The lines `selection` touches, without their ends. One it only reaches the start of
/// is not touched.
fn lines(text: &str, selection: &Range<usize>) -> Vec<Range<usize>> {
    let first = text[..selection.start].rfind('\n').map_or(0, |n| n + 1);
    let mut out = Vec::new();
    let mut start = first;
    loop {
        let end = text[start..].find('\n').map_or(text.len(), |n| start + n);
        out.push(start..end);
        start = end + 1;
        if start >= selection.end || end == text.len() {
            return out;
        }
    }
}

/// How many bytes of spaces and tabs `line` starts with.
fn leading(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Tab: indents the lines selected by `unit`, or goes to the next stop.
pub fn indent(text: &str, selection: Range<usize>, unit: &str) -> Edit {
    let lines = lines(text, &selection);
    let whole = !selection.is_empty() && selection.start == lines[0].start;
    let several = text[selection.clone()].contains('\n');
    if several || (whole && selection.end >= lines[0].end) {
        let changes: Vec<Change> = lines
            .iter()
            .filter(|l| !text[(*l).clone()].trim().is_empty())
            .map(|l| Change {
                at: l.start,
                removed: 0,
                inserted: unit.to_string(),
            })
            .collect();
        return apply(text, selection, &changes);
    }
    let inserted = if unit.starts_with('\t') {
        unit.to_string()
    } else {
        let column = text[lines[0].start..selection.start].chars().count();
        " ".repeat(unit.len() - column % unit.len())
    };
    replace(text, selection, &inserted)
}

/// `selection` replaced by `with`, the cursor after it.
pub(super) fn replace(text: &str, selection: Range<usize>, with: &str) -> Edit {
    let mut out = text.to_string();
    let at = selection.start + with.len();
    out.replace_range(selection, with);
    Edit {
        text: out,
        selection: at..at,
    }
}

/// Shift+Tab: takes one `unit`, or what there is of it, from the start of each line
/// selected; `None` if no line has any.
pub fn unindent(text: &str, selection: Range<usize>, unit: &str) -> Option<Edit> {
    let width = if unit.starts_with('\t') {
        4
    } else {
        unit.len()
    };
    let changes: Vec<Change> = lines(text, &selection)
        .into_iter()
        .filter_map(|l| {
            let line = &text[l.clone()];
            let removed = if line.starts_with('\t') {
                1
            } else {
                line.bytes().take_while(|&b| b == b' ').count().min(width)
            };
            (removed > 0).then_some(Change {
                at: l.start,
                removed,
                inserted: String::new(),
            })
        })
        .collect();
    (!changes.is_empty()).then(|| apply(text, selection, &changes))
}

/// Enter: a new line that starts as the cursor's line does.
pub fn new_line(text: &str, selection: Range<usize>) -> Edit {
    let start = text[..selection.start].rfind('\n').map_or(0, |n| n + 1);
    let before = &text[start..selection.start];
    let with = format!("\n{}", &before[..leading(before)]);
    replace(text, selection, &with)
}

/// Ctrl+/: makes the lines selected comments, or takes the marks away if they all are;
/// `None` for blank lines alone, or a language without line comments.
pub fn toggle_comment(text: &str, selection: Range<usize>, language: Language) -> Option<Edit> {
    let mark = match language {
        Language::Cpp | Language::Rust => "//",
        Language::Toml => "#",
        Language::Plain => return None,
    };
    let lines: Vec<Range<usize>> = lines(text, &selection)
        .into_iter()
        .filter(|l| !text[l.clone()].trim().is_empty())
        .collect();
    let indents = lines.iter().map(|l| leading(&text[l.clone()]));
    let least = indents.clone().min()?;
    let all = lines
        .iter()
        .zip(indents)
        .all(|(l, i)| text[l.start + i..l.end].starts_with(mark));
    let changes: Vec<Change> = lines
        .iter()
        .map(|l| {
            if all {
                let at = l.start + leading(&text[l.clone()]);
                let space = text[at + mark.len()..l.end].starts_with(' ');
                Change {
                    at,
                    removed: mark.len() + usize::from(space),
                    inserted: String::new(),
                }
            } else {
                Change {
                    at: l.start + least,
                    removed: 0,
                    inserted: format!("{mark} "),
                }
            }
        })
        .collect();
    Some(apply(text, selection, &changes))
}

/// What one indentation is in `text`: as its first indented line has it, else as the
/// language is usually written (2 spaces for a sketch, 4 for Rust).
pub fn indent_unit(text: &str, language: Language) -> String {
    for line in text.lines() {
        let rest = line.trim_start_matches([' ', '\t']);
        if line.starts_with('\t') && !rest.is_empty() {
            return "\t".into();
        }
        let spaces = line.len() - rest.len();
        if (2..=8).contains(&spaces) && !rest.is_empty() && !rest.starts_with('*') {
            return " ".repeat(spaces);
        }
    }
    match language {
        Language::Cpp => "  ".into(),
        _ => "    ".into(),
    }
}

/// The line and the column of the byte `at`, both from 1, the column in letters.
pub fn line_column(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at];
    let start = before.rfind('\n').map_or(0, |n| n + 1);
    (
        before.bytes().filter(|&b| b == b'\n').count() + 1,
        before[start..].chars().count() + 1,
    )
}

/// The byte `lines` lines below `at` (above, if negative), in the same column or at the
/// end of a shorter line; the first line or the last past the ends.
pub fn lines_away(text: &str, at: usize, lines: isize) -> usize {
    let (line, column) = line_column(text, at);
    let start = line_start(text, line.saturating_add_signed(lines).max(1));
    let to = text[start..].split('\n').next().unwrap_or_default();
    let inside = to.char_indices().nth(column - 1);
    start + inside.map_or(to.len(), |(n, _)| n)
}

/// The byte where line `line` (from 1) starts; the last line's for one past it.
pub fn line_start(text: &str, line: usize) -> usize {
    let mut start = 0;
    for _ in 1..line {
        match text[start..].find('\n') {
            Some(n) => start += n + 1,
            None => break,
        }
    }
    start
}

/// The byte of the character `column` (from 1) of the line `line` of `text`, or of the
/// line's end if it has fewer.
pub fn position(text: &str, line: usize, column: usize) -> usize {
    let start = line_start(text, line);
    let line = text[start..].split('\n').next().unwrap_or_default();
    line.char_indices()
        .nth(column.saturating_sub(1))
        .map_or(start + line.len(), |(at, _)| start + at)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_column_past_the_lines_end_is_its_end() {
        let text = "a\nñb\nc";
        for (line, column, at) in [
            (2, 1, 2),
            (2, 2, 4),
            (2, 3, 5),
            (2, 9, 5),
            (3, 0, 6),
            (9, 9, 7),
        ] {
            assert_eq!(super::position(text, line, column), at, "{line}:{column}");
        }
    }

    use super::*;

    /// The text and the selection written as one: `[` and `]` around it, `|` when empty.
    fn read(marked: &str) -> (String, Range<usize>) {
        if let Some(at) = marked.find('|') {
            return (marked.replacen('|', "", 1), at..at);
        }
        let start = marked.find('[').unwrap();
        let end = marked.find(']').unwrap() - 1;
        let text = marked.replacen('[', "", 1).replacen(']', "", 1);
        (text, start..end)
    }

    fn write(edit: &Edit) -> String {
        let (s, e) = (edit.selection.start, edit.selection.end);
        let t = &edit.text;
        if s == e {
            format!("{}|{}", &t[..s], &t[s..])
        } else {
            format!("{}[{}]{}", &t[..s], &t[s..e], &t[e..])
        }
    }

    #[test]
    fn tab_indents() {
        let tab = |marked: &str, unit: &str| {
            let (text, at) = read(marked);
            write(&indent(&text, at, unit))
        };
        // Nothing selected: to the next stop.
        assert_eq!(tab("|a", "  "), "  |a");
        assert_eq!(tab("ab|", "    "), "ab  |");
        assert_eq!(tab("\nñ|", "  "), "\nñ |");
        assert_eq!(tab("a|", "\t"), "a\t|");
        // Part of a line: replaced, as typing does.
        assert_eq!(tab("a[bc]d", "  "), "a |d");
        // Whole lines or several: every line that has text.
        assert_eq!(tab("a[b\n\nc]d\ne", "  "), "  a[b\n\n  c]d\ne");
        assert_eq!(tab("[ab\n]cd", "  "), "[  ab\n]cd");
        assert_eq!(tab("[ab]", "  "), "[  ab]");
    }

    #[test]
    fn shift_tab_unindents() {
        let back = |marked: &str, unit: &str| {
            let (text, at) = read(marked);
            unindent(&text, at, unit).map(|e| write(&e))
        };
        assert_eq!(back("    a|", "  ").unwrap(), "  a|");
        assert_eq!(back(" a|", "  ").unwrap(), "a|");
        assert_eq!(back("\ta|", "  ").unwrap(), "a|");
        assert_eq!(back("  |  a", "    ").unwrap(), "|a");
        assert_eq!(back("  a[b\n c\nd]", "  ").unwrap(), "a[b\nc\nd]");
        assert_eq!(back("  a\n[  b\n]  c", "  ").unwrap(), "  a\n[b\n]  c");
        assert_eq!(back("a|", "  "), None);
    }

    #[test]
    fn enter_keeps_the_indentation() {
        let enter = |marked: &str| {
            let (text, at) = read(marked);
            write(&new_line(&text, at))
        };
        assert_eq!(enter("  a|b"), "  a\n  |b");
        assert_eq!(enter("\t a|"), "\t a\n\t |");
        assert_eq!(enter("x\n    f() {|\n}"), "x\n    f() {\n    |\n}");
        assert_eq!(enter("  a[bc]d"), "  a\n  |d");
        // Within the indentation: only what is before the cursor.
        assert_eq!(enter(" |  a"), " \n |  a");
        assert_eq!(enter("|"), "\n|");
    }

    #[test]
    fn a_comment_goes_on_and_off() {
        let comment = |marked: &str, language: Language| {
            let (text, at) = read(marked);
            toggle_comment(&text, at, language).map(|e| write(&e))
        };
        let c = |marked: &str| comment(marked, Language::Cpp).unwrap();
        assert_eq!(c("  a|b;"), "  // a|b;");
        assert_eq!(c("  // a|b;"), "  a|b;");
        assert_eq!(c("  //a|b;"), "  a|b;");
        // Several lines: at the least indentation, blank lines left alone; on while any
        // line is not a comment.
        assert_eq!(c("  [a\n\n    b]"), "  [// a\n\n  //   b]");
        assert_eq!(c("  [// a\n\n  //   b]"), "  [a\n\n    b]");
        assert_eq!(c("  // [a\n\n  //   b]"), "  [a\n\n    b]");
        assert_eq!(c("[// a\nb]"), "[// // a\n// b]");
        assert_eq!(c("[a\n]b"), "[// a\n]b");
        // The cursor inside the mark that goes.
        assert_eq!(c("/|/ a"), "|a");
        assert_eq!(comment("a| = 1", Language::Toml).unwrap(), "# a| = 1");
        assert_eq!(comment("a|", Language::Rust).unwrap(), "// a|");
        assert_eq!(comment("a|", Language::Plain), None);
        // Nothing but blank lines: nothing to do.
        assert_eq!(comment("[\n\n]", Language::Cpp), None);
    }

    #[test]
    fn the_unit_is_the_files_own() {
        let unit = |text: &str, l| indent_unit(text, l);
        assert_eq!(unit("a\n    b\n        c", Language::Cpp), "    ");
        assert_eq!(unit("a\n\tb", Language::Cpp), "\t");
        // A comment's stars are not an indentation.
        assert_eq!(unit("/*\n * a\n */\nf {\n   b\n", Language::Cpp), "   ");
        assert_eq!(unit("a\n", Language::Cpp), "  ");
        assert_eq!(unit("a\n", Language::Rust), "    ");
        // A line far to the right is an alignment, not a unit.
        assert_eq!(unit("f(a,\n              b)", Language::Cpp), "  ");
    }

    #[test]
    fn some_lines_away() {
        let text = "añb\nc\ndef\n";
        assert_eq!(lines_away(text, 4, 1), 6);
        assert_eq!(lines_away(text, 4, 2), 10);
        assert_eq!(lines_away(text, 10, -2), 4);
        assert_eq!(lines_away(text, 9, -9), 3);
        assert_eq!(lines_away(text, 0, 9), text.len());
    }

    #[test]
    fn a_position_is_a_line_and_a_column() {
        assert_eq!(line_column("", 0), (1, 1));
        assert_eq!(line_column("ab\nñc", 6), (2, 3));
        assert_eq!(line_column("ab\n", 3), (2, 1));
        assert_eq!(line_start("ab\ncd\ne", 2), 3);
        assert_eq!(line_start("ab\ncd\ne", 3), 6);
        // Past the end, or line 0: the last line, the first.
        assert_eq!(line_start("ab\ncd", 9), 3);
        assert_eq!(line_start("ab\ncd", 0), 0);
    }
}
