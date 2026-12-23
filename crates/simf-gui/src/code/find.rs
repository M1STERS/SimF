//! Find and replace in a text.

use std::ops::Range;

/// How Find compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    /// `a` is not `A`.
    pub case: bool,
    /// Only where no letter, digit or `_` goes on with it.
    pub word: bool,
}

/// Whether `c` is part of a word.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// How many bytes of the start of `text` are `what` (in lower case), whatever their
/// case.
fn folded(text: &str, what: &[char]) -> Option<usize> {
    let mut left = what.iter();
    for (at, c) in text.char_indices() {
        if left.as_slice().is_empty() {
            return Some(at);
        }
        for lower in c.to_lowercase() {
            if left.next() != Some(&lower) {
                return None;
            }
        }
    }
    left.as_slice().is_empty().then_some(text.len())
}

/// Where `what` is in `text`, in order, none overlapping another.
pub fn matches(text: &str, what: &str, options: Options) -> Vec<Range<usize>> {
    let (Some(first), Some(last)) = (what.chars().next(), what.chars().next_back()) else {
        return Vec::new();
    };
    let lower: Vec<char> = what.chars().flat_map(char::to_lowercase).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let hit = if options.case {
            text[at..].find(what).map(|n| at + n..at + n + what.len())
        } else {
            text[at..]
                .char_indices()
                .find_map(|(n, _)| folded(&text[at + n..], &lower).map(|l| at + n..at + n + l))
        };
        let Some(hit) = hit else {
            break;
        };
        let alone = !options.word
            || !(word(first) && text[..hit.start].chars().next_back().is_some_and(word)
                || word(last) && text[hit.end..].chars().next().is_some_and(word));
        if alone {
            at = hit.end;
            found.push(hit);
        } else {
            at = hit.start + text[hit.start..].chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

/// `text` with every match of `what` replaced by `with`, and how many there were;
/// `None` without any.
pub fn replace_all(
    text: &str,
    what: &str,
    with: &str,
    options: Options,
) -> Option<(String, usize)> {
    let found = matches(text, what, options);
    if found.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for m in &found {
        out.push_str(&text[from..m.start]);
        out.push_str(with);
        from = m.end;
    }
    out.push_str(&text[from..]);
    Some((out, found.len()))
}

/// The first of `found` at the byte `from` or after it, else the first of all.
pub fn next(found: &[Range<usize>], from: usize) -> Option<usize> {
    let after = found.iter().position(|m| m.start >= from);
    after.or((!found.is_empty()).then_some(0))
}

/// The last of `found` before the byte `from`, else the last of all.
pub fn previous(found: &[Range<usize>], from: usize) -> Option<usize> {
    let before = found.iter().rposition(|m| m.start < from);
    before.or(found.len().checked_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, what: &str, case: bool, word: bool) -> Vec<Range<usize>> {
        matches(text, what, Options { case, word })
    }

    #[test]
    fn every_match_is_found_to_the_ends_of_the_text() {
        assert_eq!(found("ab ab ab", "ab", true, false), [0..2, 3..5, 6..8]);
        // They do not overlap.
        assert_eq!(found("aaaaa", "aa", true, false), [0..2, 2..4]);
        assert_eq!(found("ab", "abc", true, false), []);
        assert_eq!(found("", "a", true, false), []);
        assert_eq!(found("a", "", true, false), []);
    }

    #[test]
    fn case_counts_only_when_asked() {
        assert_eq!(found("Knob KNOB knob", "knob", true, false), vec![10..14]);
        assert_eq!(
            found("Knob KNOB knob", "knOB", false, false),
            [0..4, 5..9, 10..14]
        );
        // Beyond ASCII; and letters whose lower case is longer or shorter in bytes.
        assert_eq!(found("AÑO año", "año", false, false), [0..4, 5..9]);
        assert_eq!(found("xİy", "i\u{307}Y", false, false), vec![1..4]);
        assert_eq!(found("5\u{212A} 5k", "5K", false, false), [0..4, 5..7]);
        // Half of a letter's lower case is not a match.
        assert_eq!(found("İ", "i", false, false), []);
    }

    #[test]
    fn a_whole_word_has_no_letter_beside_it() {
        assert_eq!(
            found("led led1 _led (led) ñled led", "led", true, true),
            [0..3, 15..18, 26..29]
        );
        // What is no word itself needs only the ends that are letters checked.
        assert_eq!(found("a+=b", "+=", true, true), vec![1..3]);
        assert_eq!(found("x.led led.x", ".led", true, true), vec![1..5]);
    }

    #[test]
    fn replace_all_replaces_each_match_once() {
        let o = Options {
            case: false,
            word: false,
        };
        assert_eq!(
            replace_all("a b A", "a", "aa", o),
            Some(("aa b aa".to_string(), 2))
        );
        assert_eq!(replace_all("ñañ", "ñ", "", o), Some(("a".to_string(), 2)));
        assert_eq!(replace_all("abc", "x", "y", o), None);
    }

    #[test]
    fn the_next_match_goes_round() {
        let all = [2..3, 5..6, 9..10];
        assert_eq!(next(&all, 0), Some(0));
        assert_eq!(next(&all, 3), Some(1));
        assert_eq!(next(&all, 5), Some(1));
        assert_eq!(next(&all, 10), Some(0));
        assert_eq!(previous(&all, 9), Some(1));
        assert_eq!(previous(&all, 2), Some(2));
        assert_eq!(next(&[], 0), None);
        assert_eq!(previous(&[], 0), None);
    }
}
