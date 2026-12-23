//! A source file open in the editor: read and written so that what is not edited stays
//! as it was, byte for byte, and never written over what another program saved.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::highlight::Language;
use super::history::{History, difference};

/// How the lines of a file end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    Lf,
    CrLf,
    /// Some one way, some the other: the text keeps the `\r`s it has.
    Mixed,
}

/// What another program did to a file with changes not saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    /// It wrote another text.
    Changed,
    /// It deleted the file, or moved it.
    Deleted,
}

/// What a look at the disk found ([`CodeFile::check_disk`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disk {
    /// The file as it was read or written.
    Same,
    /// Another text, now the one open (it had no changes of its own).
    Reloaded,
    /// Another text, or no file, while the one open has changes not saved: the user
    /// chooses ([`CodeFile::reload`], [`CodeFile::keep_mine`]).
    Conflict,
    /// No file any more, and nothing here that it did not have.
    Gone,
}

/// What a file's bytes say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    text: String,
    ending: Ending,
    /// Whether it starts with a byte-order mark.
    mark: bool,
}

const MARK: &str = "\u{FEFF}";

/// The text of a file's `bytes`; `None` if they are not UTF-8 text.
fn decode(bytes: &[u8]) -> Option<Read> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.contains('\0') {
        return None;
    }
    let (mark, text) = match text.strip_prefix(MARK) {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let joined = text.replace("\r\n", "\n");
    // `\r\n` everywhere, or a file whose bytes the editor's `\n` alone would not give
    // back.
    let ending = if joined.len() == text.len() {
        Ending::Lf
    } else if !joined.contains('\r')
        && text.len() - joined.len() == joined.bytes().filter(|&b| b == b'\n').count()
    {
        Ending::CrLf
    } else {
        Ending::Mixed
    };
    Some(Read {
        text: if ending == Ending::CrLf {
            joined
        } else {
            text.to_string()
        },
        ending,
        mark,
    })
}

/// When a file was written, and its length: what tells that it changed.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let data = std::fs::metadata(path).ok()?;
    Some((data.modified().ok()?, data.len()))
}

/// What a build said of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The line, from 1. It stays with its text as lines come and go above it.
    pub line: usize,
    /// Which of the build's problems it is.
    pub problem: usize,
    /// What the line shows; `None` for what is only said in Messages (a note).
    pub message: Option<String>,
    pub warning: bool,
}

fn line_ends(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count()
}

/// One change of a text: what its lines became.
struct Change<'a> {
    old: &'a str,
    /// Where each line of `old` starts.
    starts: Vec<usize>,
    /// The bytes of `old` taken out.
    from: usize,
    to: usize,
    /// The line ends taken out, and put in.
    gone: usize,
    come: usize,
    /// The line of the new text that what was put in ends on.
    last: usize,
}

impl<'a> Change<'a> {
    /// The change from `old` to `new`, no later than at the byte `limit`.
    fn new(old: &'a str, new: &str, limit: usize) -> Self {
        let (from, end) = difference(old, new, limit);
        let to = old.len() - end;
        let inserted = from..new.len() - end;
        let after = old.match_indices('\n').map(|(at, _)| at + 1);
        Self {
            old,
            starts: std::iter::once(0).chain(after).collect(),
            from,
            to,
            gone: line_ends(&old[from..to]),
            come: line_ends(&new[inserted.clone()]),
            last: line_ends(&new[..inserted.end]) + 1,
        }
    }

    /// The line the old text's `line` is now; `None` if it was taken out whole.
    fn line(&self, line: usize) -> Option<usize> {
        let row = line.saturating_sub(1).min(self.starts.len() - 1);
        let start = self.starts[row];
        let text = self.old[start..].split('\n').next().unwrap_or_default();
        // The line is where its first letter is: Enter before that moves it down.
        let first = start + text.len() - text.trim_start().len();
        if self.to <= first {
            Some(line + self.come - self.gone)
        } else if self.from > first {
            Some(line)
        } else {
            (self.to < start + text.len()).then_some(self.last)
        }
    }
}

/// A source file open in the editor.
#[derive(Debug, Clone)]
pub struct CodeFile {
    path: PathBuf,
    /// The text, each line ended by `\n` alone (but in a file that mixes both ways).
    pub text: String,
    /// The bytes of `text` selected; empty, where the cursor is.
    pub selection: Range<usize>,
    /// The end of `selection` the cursor is at.
    pub cursor: usize,
    /// Whether the view has to take `selection` (it was set here, not by the view).
    pub moved: bool,
    /// The text on the disk, as far as known.
    saved: String,
    /// The disk has something else than `saved`, and the user chose to keep this text.
    kept: bool,
    ending: Ending,
    mark: bool,
    stamp: Stamp,
    conflict: Option<Conflict>,
    history: History,
    /// What the last build said of its lines.
    pub marks: Vec<Mark>,
    /// Where each line of the last build's text is now; empty without one.
    built: Vec<Option<usize>>,
}

impl CodeFile {
    /// Opens `path`, or says why it cannot be edited here.
    pub fn open(path: &Path) -> Result<Self, String> {
        // The time first: a file written while it is read is looked at again.
        let stamp = stamp(path);
        let read = Self::read(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            saved: read.text.clone(),
            text: read.text,
            selection: 0..0,
            cursor: 0,
            moved: true,
            kept: false,
            ending: read.ending,
            mark: read.mark,
            stamp,
            conflict: None,
            history: History::default(),
            marks: Vec::new(),
            built: Vec::new(),
        })
    }

    fn read(path: &Path) -> Result<Read, String> {
        let name = name_of(path);
        let bytes = std::fs::read(path).map_err(|e| format!("Cannot open `{name}`: {e}"))?;
        decode(&bytes).ok_or_else(|| format!("`{name}` is not UTF-8 text: Open outside edits it"))
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file's own name.
    pub fn name(&self) -> String {
        name_of(&self.path)
    }

    /// What language it is in.
    pub fn language(&self) -> Language {
        Language::of(&self.path)
    }

    /// Whether the text is not what the disk has.
    pub fn is_dirty(&self) -> bool {
        self.kept || self.text != self.saved
    }

    /// What another program did to it, while the user has not chosen.
    pub fn conflict(&self) -> Option<Conflict> {
        self.conflict
    }

    /// Whether text pasted here should have its `\r\n`s made `\n`s.
    pub fn one_character_lines(&self) -> bool {
        self.ending != Ending::Mixed
    }

    /// Writes the text to the file, its line endings and mark as they were. Refused
    /// while another program's change waits for the user's choice: it is looked for
    /// first.
    pub fn save(&mut self) -> Result<(), String> {
        self.check_disk();
        match self.conflict {
            Some(Conflict::Changed) => {
                return Err(format!(
                    "`{}` is not saved: another program changed it. Choose Reload or Keep mine",
                    self.name()
                ));
            }
            Some(Conflict::Deleted) => {
                return Err(format!(
                    "`{}` is not saved: another program deleted it. Choose Discard or Keep mine",
                    self.name()
                ));
            }
            None => {}
        }
        let now = stamp(&self.path);
        if now.is_some() && now != self.stamp {
            return Err(format!(
                "`{}` is not saved: another program changed it, and it cannot be read now. \
                 Try again",
                self.name()
            ));
        }
        let mut out = String::with_capacity(self.text.len() + 16);
        if self.mark {
            out.push_str(MARK);
        }
        if self.ending == Ending::CrLf {
            out.push_str(&self.text.replace("\r\n", "\n").replace('\n', "\r\n"));
        } else {
            out.push_str(&self.text);
        }
        let result = std::fs::write(&self.path, out);
        self.written(result)
    }

    /// The text was written, or could not be, perhaps with a part of it in the file: then
    /// it stays unsaved, whatever is undone.
    fn written(&mut self, result: std::io::Result<()>) -> Result<(), String> {
        if let Err(e) = result {
            let now = stamp(&self.path);
            if now != self.stamp {
                self.stamp = now;
                self.kept = true;
            }
            return Err(format!("Cannot save `{}`: {e}", self.name()));
        }
        self.stamp = stamp(&self.path);
        self.saved.clone_from(&self.text);
        self.kept = false;
        Ok(())
    }

    /// Looks whether another program changed the file since it was read or written, and
    /// takes its text if there is nothing here to lose.
    pub fn check_disk(&mut self) -> Disk {
        let waiting = |file: &Self| match file.conflict {
            Some(_) => Disk::Conflict,
            None => Disk::Same,
        };
        let stamp = stamp(&self.path);
        // With the changes here undone, nothing is left to choose: the disk's is taken.
        let settled = self.conflict.is_some() && !self.is_dirty();
        if stamp == self.stamp && !settled {
            return waiting(self);
        }
        if stamp.is_none() {
            if !self.is_dirty() {
                return Disk::Gone;
            }
            self.stamp = None;
            self.conflict = Some(Conflict::Deleted);
            return Disk::Conflict;
        }
        // Still being written, perhaps: looked at again next time.
        let Ok(bytes) = std::fs::read(&self.path) else {
            return waiting(self);
        };
        self.stamp = stamp;
        match decode(&bytes) {
            Some(read)
                if !self.kept
                    && read.text == self.saved
                    && read.ending == self.ending
                    && read.mark == self.mark =>
            {
                self.conflict = None;
                Disk::Same
            }
            Some(read) if !self.is_dirty() || read.text == self.text => {
                self.adopt(read);
                Disk::Reloaded
            }
            _ => {
                self.conflict = Some(Conflict::Changed);
                Disk::Conflict
            }
        }
    }

    /// Takes the disk's text, as one step that undo takes back.
    fn adopt(&mut self, read: Read) {
        self.saved.clone_from(&read.text);
        self.kept = false;
        self.ending = read.ending;
        self.mark = read.mark;
        self.conflict = None;
        let mut at = self.selection.start.min(read.text.len());
        while !read.text.is_char_boundary(at) {
            at -= 1;
        }
        self.change(read.text, at..at);
    }

    /// The answer Reload: the disk's text in place of the one here.
    pub fn reload(&mut self) -> Result<(), String> {
        let stamp = stamp(&self.path);
        let read = Self::read(&self.path)?;
        self.stamp = stamp;
        self.adopt(read);
        Ok(())
    }

    /// The answer Keep mine: the next save writes this text over the other.
    pub fn keep_mine(&mut self) {
        self.conflict = None;
        self.kept = true;
    }

    /// Makes the text `text` and the selection `selection`, as one step for undo.
    pub fn change(&mut self, text: String, selection: Range<usize>) {
        self.history.record(
            &self.text,
            &text,
            self.selection.clone(),
            selection.clone(),
            None,
        );
        let old = std::mem::replace(&mut self.text, text);
        self.follow(&old, self.selection.start);
        self.select(selection);
    }

    /// Puts `lines` above the text, as one step for undo; what is selected stays so.
    pub fn insert_above(&mut self, lines: &str) {
        let old = self.text.clone();
        let selection = self.selection.clone();
        let moved = selection.start + lines.len()..selection.end + lines.len();
        self.text.insert_str(0, lines);
        self.history
            .record(&old, &self.text, selection, moved.clone(), None);
        // Nothing before it stays: two `#include` lines start alike.
        self.follow(&old, 0);
        self.select(moved);
    }

    /// A build starts, of the text on the disk: what it says of a line is about where
    /// that line goes from now on.
    pub fn build_starts(&mut self) {
        self.built = (1..=line_ends(&self.saved) + 1).map(Some).collect();
        let change = Change::new(&self.saved, &self.text, self.saved.len());
        for line in &mut self.built {
            *line = line.and_then(|l| change.line(l));
        }
    }

    /// Where the line `line` of the last build's text is now, if it still is.
    pub fn built_line(&self, line: usize) -> Option<usize> {
        let now = self.built.get(line.saturating_sub(1));
        now.copied().unwrap_or(Some(line))
    }

    /// Moves the marks with their lines: the text was `old`, and changed no later than
    /// at the byte `limit`. A line taken out whole takes its mark with it.
    fn follow(&mut self, old: &str, limit: usize) {
        if self.marks.is_empty() && self.built.is_empty() {
            return;
        }
        let change = Change::new(old, &self.text, limit);
        if change.gone == change.come {
            return;
        }
        self.marks.retain_mut(|mark| {
            let line = change.line(mark.line);
            mark.line = line.unwrap_or(mark.line);
            line.is_some()
        });
        for line in &mut self.built {
            *line = line.and_then(|l| change.line(l));
        }
    }

    /// The worst that is said of the line `line`, with the message shown there.
    pub fn mark(&self, line: usize) -> Option<(&Mark, &str)> {
        self.marks
            .iter()
            .filter(|m| m.line == line)
            .filter_map(|m| Some((m, m.message.as_deref()?)))
            .min_by_key(|(m, _)| m.warning)
    }

    /// The view typed: the text was `before`, with `from` selected, and is
    /// [`CodeFile::text`] now, with [`CodeFile::selection`]; `now` in seconds.
    pub fn typed(&mut self, before: &str, from: Range<usize>, now: f64) {
        self.follow(before, from.start);
        self.history
            .record(before, &self.text, from, self.selection.clone(), Some(now));
    }

    /// Selects `selection`, and shows it.
    pub fn select(&mut self, selection: Range<usize>) {
        self.cursor = selection.end;
        self.selection = selection;
        self.moved = true;
    }

    /// Takes back the last change; what is selected then, or `None` with nothing to
    /// take back.
    pub fn undo(&mut self) -> Option<Range<usize>> {
        let old = self.text.clone();
        let selection = self.history.undo(&mut self.text)?;
        self.follow(&old, selection.start);
        self.select(selection.clone());
        Some(selection)
    }

    /// Makes the change undone last again.
    pub fn redo(&mut self) -> Option<Range<usize>> {
        let old = self.text.clone();
        let selection = self.history.redo(&mut self.text)?;
        self.follow(&old, selection.start);
        self.select(selection.clone());
        Some(selection)
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }
}

/// The last part of `path`, to name it in a sentence.
pub fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    /// A file of its own for a test, holding `bytes`.
    fn file(test: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simf-code-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.ino");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Another program writes `bytes` to `path`, `seconds` from now on its clock.
    fn elsewhere(path: &Path, bytes: &[u8], seconds: u64) {
        std::fs::write(path, bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn a_file_is_written_as_it_was_read() {
        for (name, bytes) in [
            ("lf", b"a\nb\n".as_slice()),
            ("crlf", b"a\r\nb\r\n"),
            ("bom", b"\xEF\xBB\xBFa\r\nb"),
            ("mixed", b"a\r\nb\nc\r\n"),
            ("cr", b"a\rb\r\n"),
            ("crcrlf", b"a\r\r\nb\r\n"),
            ("empty", b""),
            ("only-bom", b"\xEF\xBB\xBF"),
            ("no-end", "ñ → é".as_bytes()),
        ] {
            let path = file(name, bytes);
            let mut open = CodeFile::open(&path).unwrap();
            assert!(!open.is_dirty(), "{name}");
            open.save().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}");
        }
    }

    #[test]
    fn an_edited_file_keeps_its_line_endings_and_mark() {
        let path = file("edited", b"\xEF\xBB\xBFa\r\nb\r\n");
        let mut open = CodeFile::open(&path).unwrap();
        // In the editor a line ends with one character, and the mark is not text.
        assert_eq!(open.text, "a\nb\n");
        open.text.push_str("c\n");
        assert!(open.is_dirty());
        open.save().unwrap();
        assert!(!open.is_dirty());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"\xEF\xBB\xBFa\r\nb\r\nc\r\n"
        );
        // Mixed line endings: each line keeps its own.
        let path = file("edited-mixed", b"a\r\nb\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.text.push_str("c\n");
        open.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"a\r\nb\nc\n");
    }

    #[test]
    fn a_mark_stays_with_its_line() {
        let path = file("marks", b"a\n  b;\n  b;\nd");
        let mut open = CodeFile::open(&path).unwrap();
        let mark = |line| Mark {
            line,
            problem: 0,
            message: Some("x".into()),
            warning: false,
        };
        let edit = |open: &mut CodeFile, range: Range<usize>, with: &str| {
            open.select(range.clone());
            let mut text = open.text.clone();
            text.replace_range(range.clone(), with);
            let end = range.start + with.len();
            open.change(text, end..end);
        };
        let lines = |open: &CodeFile| open.marks.iter().map(|m| m.line).collect::<Vec<_>>();
        open.marks = vec![mark(1), mark(3)];
        // A line above, typed; taken back and made again.
        let before = open.text.clone();
        open.select(1..1);
        open.text.insert(1, '\n');
        open.selection = 2..2;
        open.typed(&before, 1..1, 0.0);
        assert_eq!(lines(&open), [1, 4]);
        open.undo();
        assert_eq!(lines(&open), [1, 3]);
        open.redo();
        assert_eq!(lines(&open), [1, 4]);
        open.undo();
        // Enter at the marked line's end, inside it, and before its first letter.
        assert_eq!(&open.text[7..12], "  b;\n");
        edit(&mut open, 11..11, "\n");
        edit(&mut open, 10..10, "\n");
        assert_eq!(lines(&open), [1, 3]);
        edit(&mut open, 9..9, "\n  ");
        assert_eq!(lines(&open), [1, 4]);
        for _ in 0..3 {
            open.undo();
        }
        // The line above joined to it, or taken out with some of it.
        assert_eq!(lines(&open), [1, 3]);
        edit(&mut open, 6..9, "");
        assert_eq!(lines(&open), [1, 2]);
        open.undo();
        open.marks = vec![mark(1), mark(3)];
        edit(&mut open, 4..10, "");
        assert_eq!(lines(&open), [1, 2]);
        open.undo();
        open.marks = vec![mark(1), mark(3)];
        // Every line changed, none gone: all marks stay.
        edit(&mut open, 0..13, "  a\n    b;\n    b;\n  d");
        assert_eq!(lines(&open), [1, 3]);
        open.undo();
        // The marked line taken out.
        edit(&mut open, 7..12, "");
        assert_eq!(lines(&open), [1]);
        open.undo();
        // The marked line's indentation and first letter put on a line of their own.
        open.marks = vec![mark(3)];
        edit(&mut open, 8..10, "\n c");
        assert_eq!(lines(&open), [4]);
        // Enter on a marked line that is empty, as the one after a missing `}`.
        let mut open = CodeFile::open(&file("empty", b"a\n")).unwrap();
        open.marks = vec![mark(2)];
        edit(&mut open, 2..2, "\n");
        assert_eq!(lines(&open), [3]);
    }

    #[test]
    fn a_line_with_an_error_and_a_warning_shows_the_error() {
        let mut open = CodeFile::open(&file("worst", b"a\n")).unwrap();
        for (problem, warning) in [(0, true), (1, false), (2, true)] {
            open.marks.push(Mark {
                line: 1,
                problem,
                message: Some(format!("{problem}")),
                warning,
            });
        }
        assert_eq!(open.mark(1).unwrap().1, "1");
        assert!(open.mark(2).is_none());
    }

    #[test]
    fn a_file_that_is_not_utf_8_is_not_opened() {
        for bytes in [b"\xFF\xFEa\0".as_slice(), b"caf\xE9"] {
            let e = CodeFile::open(&file("latin", bytes)).unwrap_err();
            assert_eq!(e, "`a.ino` is not UTF-8 text: Open outside edits it");
        }
        // Nor one that is a program already built: a zero byte is not text.
        let e = CodeFile::open(&file("binary", b"\x7FELF\0\0")).unwrap_err();
        assert!(e.contains("not UTF-8 text"), "{e}");
        let gone = file("gone", b"").with_file_name("gone.ino");
        let e = CodeFile::open(&gone).unwrap_err();
        assert!(e.starts_with("Cannot open `gone.ino`: "), "{e}");
    }

    #[test]
    fn lines_put_above_the_text_move_its_marks_and_its_selection() {
        let path = file("above", b"#include <B.h>\nx\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.build_starts();
        open.marks.push(Mark {
            line: 1,
            problem: 0,
            message: Some("no B".into()),
            warning: false,
        });
        open.select(15..16);
        open.insert_above("#include <A.h>\n");
        assert_eq!(open.text, "#include <A.h>\n#include <B.h>\nx\n");
        assert_eq!(open.marks[0].line, 2);
        assert_eq!(open.built_line(1), Some(2));
        assert_eq!(&open.text[open.selection.clone()], "x");
        assert_eq!(open.undo(), Some(15..16));
        assert_eq!(open.text, "#include <B.h>\nx\n");
        assert_eq!(open.marks[0].line, 1);
    }

    #[test]
    fn a_save_never_writes_over_a_change_it_cannot_read() {
        let path = file("unread", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.change("b\n".into(), 0..0);
        // Something no one can read as a file in its place.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let e = open.save().unwrap_err();
        assert!(e.contains("changed it, and it cannot be read now"), "{e}");
        assert!(open.is_dirty());
    }

    #[test]
    fn a_save_cut_short_keeps_the_text_here_to_be_saved_again() {
        let path = file("short", b"abc\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.change("abcd\n".into(), 0..0);
        // A full disk: the file was emptied, and the text did not go in.
        elsewhere(&path, b"", 10);
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        assert!(open.written(Err(full)).is_err());
        // That was no other program, and undoing to what it had is still not saved.
        assert_eq!(open.check_disk(), Disk::Same);
        open.undo();
        assert_eq!((open.text.as_str(), open.is_dirty()), ("abc\n", true));
        open.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc\n");
        assert!(!open.is_dirty());
    }

    #[test]
    fn a_conflict_ends_when_the_changes_here_are_undone() {
        let path = file("undone", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.change("b\n".into(), 0..0);
        elsewhere(&path, b"c\n", 10);
        assert_eq!(open.check_disk(), Disk::Conflict);
        open.undo();
        assert_eq!(open.check_disk(), Disk::Reloaded);
        assert_eq!((open.text.as_str(), open.conflict()), ("c\n", None));
    }

    #[test]
    fn a_line_of_a_build_is_found_whatever_was_typed_since() {
        let path = file("built", b"a\nb\nc\nd\n");
        let mut open = CodeFile::open(&path).unwrap();
        let now = |open: &CodeFile| (1..=5).map(|l| open.built_line(l)).collect::<Vec<_>>();
        assert_eq!(now(&open), [1, 2, 3, 4, 5].map(Some));
        // The edit may be anywhere: the cursor is at the text's end.
        let change = |open: &mut CodeFile, text: &str| {
            let end = open.text.len();
            open.select(end..end);
            open.change(text.into(), 0..0);
        };
        // Built with a line here that is not saved, so that the build has not.
        change(&mut open, "a\nb\nx\nc\nd\n");
        open.build_starts();
        assert_eq!(now(&open), [1, 2, 4, 5, 6].map(Some));
        // At two places since; a line taken out has none.
        change(&mut open, "0\na\nb\nx\nc\nd\n");
        change(&mut open, "0\na\nb\nx\nd\n");
        change(&mut open, "0\na\nb\nx\nd\ny\n");
        assert_eq!(now(&open), [Some(2), Some(3), None, Some(5), Some(7)]);
        open.save().unwrap();
        open.build_starts();
        assert_eq!(now(&open), [1, 2, 3, 4, 5].map(Some));
    }

    #[test]
    fn a_change_on_the_disk_reloads_a_file_without_changes_of_its_own() {
        let path = file("reload", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        assert_eq!(open.check_disk(), Disk::Same);
        elsewhere(&path, b"b\r\n", 10);
        assert_eq!(open.check_disk(), Disk::Reloaded);
        assert_eq!((open.text.as_str(), open.is_dirty()), ("b\n", false));
        assert_eq!(open.check_disk(), Disk::Same);
        // It is written as the new file is.
        open.text.push_str("c\n");
        open.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"b\r\nc\r\n");
        // Undo goes back to what was there before.
        let mut open = CodeFile::open(&path).unwrap();
        elsewhere(&path, b"z\n", 20);
        open.check_disk();
        assert!(open.undo().is_some());
        assert_eq!(open.text, "b\nc\n");
        assert!(open.is_dirty());
    }

    #[test]
    fn a_file_touched_but_not_changed_is_the_same() {
        let path = file("touch", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.text.push('b');
        elsewhere(&path, b"a\n", 10);
        assert_eq!(open.check_disk(), Disk::Same);
        assert_eq!(open.conflict(), None);
        open.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"a\nb");
    }

    #[test]
    fn a_change_on_the_disk_never_replaces_unsaved_changes() {
        let path = file("conflict", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.text = "mine\n".into();
        elsewhere(&path, b"theirs\n", 10);
        assert_eq!(open.check_disk(), Disk::Conflict);
        assert_eq!(open.conflict(), Some(Conflict::Changed));
        assert_eq!(open.text, "mine\n");
        // Nor is the disk written over before the question is answered.
        assert!(open.save().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs\n");

        // Keep mine: the next save writes it.
        let mut kept = CodeFile::open(&path).unwrap();
        kept.text = "mine\n".into();
        elsewhere(&path, b"others\n", 20);
        kept.check_disk();
        kept.keep_mine();
        assert_eq!(kept.conflict(), None);
        assert_eq!(kept.check_disk(), Disk::Same);
        assert!(kept.is_dirty());
        kept.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"mine\n");

        // Reload: the disk's text; undo brings mine back.
        elsewhere(&path, b"others\n", 30);
        open.check_disk();
        open.reload().unwrap();
        assert_eq!((open.text.as_str(), open.is_dirty()), ("others\n", false));
        assert_eq!(open.conflict(), None);
        open.undo();
        assert_eq!(open.text, "mine\n");
    }

    #[test]
    fn a_save_looks_at_the_disk_first() {
        // Written by another program since the last look at it.
        let path = file("race", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        open.text = "mine\n".into();
        elsewhere(&path, b"theirs\n", 10);
        let e = open.save().unwrap_err();
        assert!(e.contains("another program changed it"), "{e}");
        assert_eq!(open.conflict(), Some(Conflict::Changed));
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs\n");
    }

    #[test]
    fn a_file_deleted_with_unsaved_changes_is_kept() {
        let path = file("deleted", b"a\n");
        let mut open = CodeFile::open(&path).unwrap();
        let mut clean = CodeFile::open(&path).unwrap();
        open.text = "mine\n".into();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(clean.check_disk(), Disk::Gone);
        assert_eq!(open.check_disk(), Disk::Conflict);
        assert_eq!(open.conflict(), Some(Conflict::Deleted));
        open.keep_mine();
        assert_eq!(open.check_disk(), Disk::Same);
        assert!(open.is_dirty());
        open.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"mine\n");
        assert!(!open.is_dirty());
    }
}
