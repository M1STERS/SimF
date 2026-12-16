//! An open schematic: its file, its undo and redo, its selection, and whether it has
//! changed since it was saved.
//!
//! Undo keeps the whole schematic as it was before each change. A schematic is a few
//! hundred items, so a copy is cheap, and restoring one cannot go wrong the way undoing
//! an edit by its inverse can.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::document::{ItemId, Schematic};
use crate::file::FileError;

/// How many changes can be undone.
pub const UNDO_LEVELS: usize = 200;

/// A state of the schematic that undo or redo returns to.
#[derive(Debug, Clone)]
struct Snapshot {
    /// What the change that left this state was ("Move", "Delete").
    label: String,
    schematic: Schematic,
    revision: u64,
}

/// An open schematic.
#[derive(Debug, Clone)]
pub struct Document {
    schematic: Schematic,
    /// The file it was read from or last saved to.
    path: Option<PathBuf>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    selection: BTreeSet<ItemId>,
    /// Every state gets a new number; the saved one is remembered.
    revision: u64,
    next_revision: u64,
    saved: Option<u64>,
    /// The last item id any state gave: an undone state gives none of them again.
    last_id: u64,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(Schematic::new())
    }
}

impl Document {
    /// A new, unsaved document holding `schematic` (an empty one counts as saved: there
    /// is nothing to lose).
    pub fn new(schematic: Schematic) -> Self {
        let saved = schematic.is_empty().then_some(0);
        Self {
            last_id: schematic.last_id(),
            schematic,
            path: None,
            undo: Vec::new(),
            redo: Vec::new(),
            selection: BTreeSet::new(),
            revision: 0,
            next_revision: 1,
            saved,
        }
    }

    /// Reads the schematic file `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FileError> {
        let path = path.as_ref();
        let mut document = Self::new(Schematic::load(path)?);
        document.path = Some(path.to_path_buf());
        document.saved = Some(document.revision);
        Ok(document)
    }

    /// Writes the schematic to its file.
    pub fn save(&mut self) -> std::io::Result<()> {
        let path = self.path.clone().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the schematic has no file yet",
            )
        })?;
        self.save_as(path)
    }

    /// Writes the schematic to `path`, which becomes its file.
    pub fn save_as(&mut self, path: impl AsRef<Path>) -> std::io::Result<()> {
        self.schematic.save(path.as_ref())?;
        self.path = Some(path.as_ref().to_path_buf());
        self.saved = Some(self.revision);
        Ok(())
    }

    /// The schematic.
    pub fn schematic(&self) -> &Schematic {
        &self.schematic
    }

    /// Its file, once it has one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The folder netlists of this schematic are read in: its file's, or `.` before it
    /// has one.
    pub fn folder(&self) -> PathBuf {
        match self.path.as_deref().and_then(Path::parent) {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::from("."),
        }
    }

    /// The title a netlist gets when the schematic has none: its file's name.
    pub fn fallback_title(&self) -> String {
        self.path.as_deref().and_then(Path::file_name).map_or_else(
            || "untitled schematic".into(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// The number of the schematic's current state: it changes with every change, undo
    /// and redo, and comes back with the state (what was drawn for it can be kept).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether it has changed since it was read or saved.
    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.revision)
    }

    /// Changes the schematic with `edit`, as one step that undo takes back, named
    /// `label`. An edit that changes nothing leaves no step. Whether it changed
    /// anything.
    pub fn change(&mut self, label: impl Into<String>, edit: impl FnOnce(&mut Schematic)) -> bool {
        let before = self.schematic.clone();
        edit(&mut self.schematic);
        self.last_id = self.last_id.max(self.schematic.last_id());
        if self.schematic == before {
            return false;
        }
        self.undo.push(Snapshot {
            label: label.into(),
            schematic: before,
            revision: self.revision,
        });
        if self.undo.len() > UNDO_LEVELS {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self.next_revision;
        self.next_revision += 1;
        self.drop_missing_from_selection();
        true
    }

    /// What undo would take back, if anything.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    /// What redo would do again, if anything.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    /// Takes back the last change; whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        let current = Snapshot {
            label: previous.label.clone(),
            schematic: std::mem::replace(&mut self.schematic, previous.schematic),
            revision: self.revision,
        };
        self.revision = previous.revision;
        self.schematic.skip_ids_to(self.last_id);
        self.redo.push(current);
        self.drop_missing_from_selection();
        true
    }

    /// Does the last undone change again; whether there was one.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let current = Snapshot {
            label: next.label.clone(),
            schematic: std::mem::replace(&mut self.schematic, next.schematic),
            revision: self.revision,
        };
        self.revision = next.revision;
        self.schematic.skip_ids_to(self.last_id);
        self.undo.push(current);
        self.drop_missing_from_selection();
        true
    }

    /// The selected items.
    pub fn selection(&self) -> &BTreeSet<ItemId> {
        &self.selection
    }

    /// Selects `items` (those the schematic has) instead of the current selection.
    pub fn select(&mut self, items: impl IntoIterator<Item = ItemId>) {
        self.selection = items
            .into_iter()
            .filter(|&id| self.schematic.contains(id))
            .collect();
    }

    /// Selects nothing.
    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    fn drop_missing_from_selection(&mut self) {
        let schematic = &self.schematic;
        self.selection.retain(|&id| schematic.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Point;

    fn wire(document: &mut Document, n: i32) -> ItemId {
        let mut id = ItemId(0);
        document.change(format!("wire {n}"), |s| {
            id = s.add_wire(Point::new(0, n), Point::new(5, n));
        });
        id
    }

    #[test]
    fn undo_and_redo_return_the_exact_states() {
        let mut d = Document::default();
        let mut states = vec![d.schematic().clone()];
        for n in 0..10 {
            wire(&mut d, n);
            states.push(d.schematic().clone());
        }
        for k in (0..10).rev() {
            assert_eq!(d.undo_label(), Some(format!("wire {k}").as_str()));
            assert!(d.undo());
            assert_eq!(d.schematic(), &states[k]);
        }
        assert!(!d.undo());
        for state in &states[1..] {
            assert!(d.redo());
            assert_eq!(d.schematic(), state);
        }
        assert!(!d.redo());
    }

    #[test]
    fn a_change_after_undo_clears_redo() {
        let mut d = Document::default();
        wire(&mut d, 1);
        wire(&mut d, 2);
        d.undo();
        assert_eq!(d.redo_label(), Some("wire 2"));
        wire(&mut d, 3);
        assert_eq!(d.redo_label(), None);
        assert!(!d.redo());
        // A change that changes nothing is no step and keeps redo.
        d.undo();
        assert!(!d.change("nothing", |_| {}));
        assert_eq!(d.redo_label(), Some("wire 3"));
    }

    #[test]
    fn undo_keeps_the_last_levels() {
        let mut d = Document::default();
        for n in 0..(UNDO_LEVELS as i32 + 5) {
            wire(&mut d, n);
        }
        let mut undone = 0;
        while d.undo() {
            undone += 1;
        }
        assert_eq!(undone, UNDO_LEVELS);
        // The oldest five stay: what undo cannot reach is not lost.
        assert_eq!(d.schematic().wires.len(), 5);
    }

    #[test]
    fn ids_are_not_given_again_after_undo() {
        let mut d = Document::default();
        let a = wire(&mut d, 1);
        d.undo();
        let b = wire(&mut d, 2);
        assert_ne!(a, b);
        d.undo();
        d.redo();
        let c = wire(&mut d, 3);
        assert!(c != a && c != b);
        // Adding and removing an item changes nothing.
        assert!(!d.change("add and remove", |s| {
            let id = s.add_ground(Point::new(0, 0));
            s.remove(id);
        }));
    }

    #[test]
    fn the_selection_drops_what_undo_removes() {
        let mut d = Document::default();
        let a = wire(&mut d, 1);
        let b = wire(&mut d, 2);
        d.select([a, b, ItemId(999)]);
        assert_eq!(d.selection().len(), 2);
        d.undo();
        assert_eq!(d.selection().iter().copied().collect::<Vec<_>>(), [a]);
        d.redo();
        assert_eq!(d.selection().len(), 1);
    }

    #[test]
    fn dirty_follows_the_saved_state() {
        let dir = std::env::temp_dir().join(format!("simf-schematic-dirty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.simf");
        let mut d = Document::default();
        assert!(!d.is_dirty());
        wire(&mut d, 1);
        assert!(d.is_dirty());
        d.save_as(&path).unwrap();
        assert!(!d.is_dirty());
        wire(&mut d, 2);
        assert!(d.is_dirty());
        d.undo();
        assert!(!d.is_dirty(), "back at the saved state");
        d.undo();
        assert!(d.is_dirty());
        d.redo();
        assert!(!d.is_dirty());
        let reopened = Document::open(&path).unwrap();
        assert!(!reopened.is_dirty());
        assert_eq!(reopened.schematic().wires.len(), 1);
        assert_eq!(reopened.folder(), dir);
        assert_eq!(reopened.fallback_title(), "a.simf");
    }
}
