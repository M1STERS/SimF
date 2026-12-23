//! Undo and redo for one file. Each step holds only the text it changed. The cursor's
//! own moves are not steps, and moving it does not lose what can be redone.

use std::ops::Range;

/// How many steps are kept.
pub const STEPS: usize = 1000;
/// How many bytes of text the steps may hold together (the last step always stays).
const BYTES: usize = 32 << 20;
/// Typing goes on with the same step until a pause this long, in seconds.
const PAUSE: f64 = 1.0;

/// One change: at the byte `at`, `removed` became `inserted`.
#[derive(Debug, Clone)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    /// What was selected before and after it.
    before: Range<usize>,
    after: Range<usize>,
}

/// How many bytes `old` and `new` share at their start, `limit` at most, and at their end.
pub fn difference(old: &str, new: &str, limit: usize) -> (usize, usize) {
    let limit = old.len().min(new.len()).min(limit);
    let mut at = old.as_bytes()[..limit]
        .iter()
        .zip(new.as_bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(at) || !new.is_char_boundary(at) {
        at -= 1;
    }
    let room = old.len().min(new.len()) - at;
    let mut end = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
        end -= 1;
    }
    (at, end)
}

/// The changes made to a text, and those taken back.
#[derive(Debug, Clone, Default)]
pub struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    /// When the last step was typed, while typing may go on with it.
    open: Option<f64>,
}

impl History {
    /// The text went from `old` to `new`, and the selection from `before` to `after`.
    /// `now` is when, in seconds, for typing: what is typed without a pause, a new word
    /// or a new line is one step. Without it the change is a step of its own.
    pub fn record(
        &mut self,
        old: &str,
        new: &str,
        before: Range<usize>,
        after: Range<usize>,
        now: Option<f64>,
    ) {
        if old == new {
            return;
        }
        // The change starts no later than the selection it replaced: that tells a letter
        // typed before its like from one typed after it.
        let (at, end) = difference(old, new, before.start);
        let step = Step {
            at,
            removed: old[at..old.len() - end].to_string(),
            inserted: new[at..new.len() - end].to_string(),
            before,
            after,
        };
        self.undone.clear();
        let goes_on = now
            .zip(self.open)
            .is_some_and(|(now, last)| now - last < PAUSE);
        self.open = now;
        if goes_on
            && let Some(last) = self.done.last_mut()
            && last.take(&step)
        {
            return;
        }
        self.done.push(step);
        let mut bytes: usize = self.done.iter().map(Step::bytes).sum();
        while self.done.len() > STEPS || (bytes > BYTES && self.done.len() > 1) {
            bytes -= self.done.remove(0).bytes();
        }
    }

    /// Takes back the last step in `text`, and gives what was selected before it.
    pub fn undo(&mut self, text: &mut String) -> Option<Range<usize>> {
        let step = self.done.pop()?;
        self.open = None;
        text.replace_range(step.at..step.at + step.inserted.len(), &step.removed);
        let selection = step.before.clone();
        self.undone.push(step);
        Some(selection)
    }

    /// Makes the last step undone again in `text`, and gives what was selected after it.
    pub fn redo(&mut self, text: &mut String) -> Option<Range<usize>> {
        let step = self.undone.pop()?;
        self.open = None;
        text.replace_range(step.at..step.at + step.removed.len(), &step.inserted);
        let selection = step.after.clone();
        self.done.push(step);
        Some(selection)
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }
}

impl Step {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }

    /// Joins `next` to this step if it goes on with it: the next letter of a word, or
    /// one more letter deleted backwards.
    fn take(&mut self, next: &Step) -> bool {
        let types = next.removed.is_empty()
            && !self.inserted.is_empty()
            && next.at == self.at + self.inserted.len()
            && !next.inserted.contains('\n')
            && !self.inserted.ends_with('\n')
            // A space after a word starts the next one.
            && !(next.inserted.starts_with(char::is_whitespace)
                && !self.inserted.ends_with(char::is_whitespace));
        let deletes = next.inserted.is_empty()
            && self.inserted.is_empty()
            && next.at + next.removed.len() == self.at;
        if types {
            self.inserted.push_str(&next.inserted);
        } else if deletes {
            self.at = next.at;
            self.removed.insert_str(0, &next.removed);
        } else {
            return false;
        }
        self.after = next.after.clone();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text typed into, as the editor records it.
    struct Typed {
        text: String,
        history: History,
    }

    impl Typed {
        fn new(text: &str) -> Self {
            Self {
                text: text.into(),
                history: History::default(),
            }
        }

        /// Replaces the bytes `range` with `with` at the time `now`, the cursor being at
        /// `from`.
        fn edit(&mut self, range: Range<usize>, with: &str, from: Range<usize>, now: f64) {
            let before = self.text.clone();
            let end = range.start + with.len();
            self.text.replace_range(range, with);
            self.history
                .record(&before, &self.text, from, end..end, Some(now));
        }

        fn type_at(&mut self, at: usize, what: &str, now: f64) {
            let mut at = at;
            for c in what.chars() {
                self.edit(at..at, &c.to_string(), at..at, now);
                at += c.len_utf8();
            }
        }

        fn undo(&mut self) -> Option<Range<usize>> {
            self.history.undo(&mut self.text)
        }

        fn redo(&mut self) -> Option<Range<usize>> {
            self.history.redo(&mut self.text)
        }
    }

    #[test]
    fn a_word_typed_is_one_step() {
        let mut t = Typed::new("x\n");
        t.type_at(1, " = año;", 0.0);
        assert_eq!(t.text, "x = año;\n");
        t.type_at(9, " // a", 0.2);
        assert_eq!(t.undo(), Some(12..12));
        assert_eq!(t.text, "x = año; //\n");
        assert_eq!(t.undo(), Some(9..9));
        assert_eq!(t.text, "x = año;\n");
        while t.undo().is_some() {}
        assert_eq!(t.text, "x\n");
        while t.redo().is_some() {}
        assert_eq!(t.text, "x = año; // a\n");
        assert!(!t.history.can_redo() && t.history.can_undo());
    }

    #[test]
    fn a_pause_a_new_line_or_another_place_starts_a_step() {
        let mut t = Typed::new("");
        t.type_at(0, "ab", 0.0);
        t.type_at(2, "cd", 5.0);
        t.type_at(4, "\n", 5.1);
        t.type_at(5, "ef", 5.2);
        t.type_at(0, "g", 5.3);
        let mut seen = vec![t.text.clone()];
        while t.undo().is_some() {
            seen.push(t.text.clone());
        }
        assert_eq!(seen, ["gabcd\nef", "abcd\nef", "abcd\n", "abcd", "ab", ""]);
    }

    #[test]
    fn backspaces_are_one_step_and_apart_from_what_was_typed() {
        let mut t = Typed::new("");
        t.type_at(0, "abcd", 0.0);
        for at in [4, 3, 2] {
            t.edit(at - 1..at, "", at..at, 0.1);
        }
        assert_eq!(t.text, "a");
        assert_eq!(t.undo(), Some(4..4));
        assert_eq!(t.text, "abcd");
        t.undo();
        assert_eq!(t.text, "");
    }

    #[test]
    fn the_change_is_found_where_the_cursor_was() {
        // An `l` typed before two others: told apart from one typed after them.
        let mut t = Typed::new("hello");
        t.edit(2..2, "l", 2..2, 0.0);
        t.edit(3..3, "x", 3..3, 0.1);
        assert_eq!(t.text, "helxllo");
        assert_eq!(t.undo(), Some(2..2));
        assert_eq!(t.text, "hello");
    }

    #[test]
    fn an_edit_after_an_undo_ends_what_could_be_redone() {
        let mut t = Typed::new("");
        t.type_at(0, "a", 0.0);
        t.undo();
        assert!(t.history.can_redo());
        t.type_at(0, "b", 0.1);
        assert!(!t.history.can_redo());
        assert!(t.redo().is_none());
        t.undo();
        assert_eq!(t.text, "");
    }

    #[test]
    fn a_change_of_the_window_is_a_step_of_its_own() {
        // Replace all, a comment, a reload: no time, so never joined to typing.
        let mut t = Typed::new("a");
        t.type_at(1, "b", 0.0);
        let before = t.text.clone();
        t.text = "xyñ".into();
        t.history.record(&before, &t.text, 2..2, 0..4, None);
        t.type_at(4, "z", 0.0);
        t.undo();
        assert_eq!(t.text, "xyñ");
        assert_eq!(t.undo(), Some(2..2));
        assert_eq!(t.text, "ab");
        assert_eq!(t.redo(), Some(0..4));
        assert_eq!(t.text, "xyñ");
    }

    #[test]
    fn letters_that_share_bytes_are_not_cut() {
        // é is C3 A9 and è C3 A8; ĩ is C4 A9: a shared first or last byte is no boundary.
        for (a, b) in [
            ("é", "è"),
            ("é", "ĩ"),
            ("aéb", "aèb"),
            ("é", "éé"),
            ("éé", "é"),
        ] {
            let mut t = Typed::new(a);
            t.text = b.into();
            t.history.record(a, b, a.len()..a.len(), 0..0, None);
            t.undo();
            assert_eq!(t.text, a, "{b}");
            t.redo();
            assert_eq!(t.text, b, "{a}");
        }
    }

    #[test]
    fn it_forgets_the_oldest_steps() {
        let mut t = Typed::new("");
        for k in 0..STEPS + 5 {
            t.type_at(0, "a", 10.0 * k as f64);
        }
        let mut undone = 0;
        while t.undo().is_some() {
            undone += 1;
        }
        assert_eq!((undone, t.text.len()), (STEPS, 5));
    }
}
