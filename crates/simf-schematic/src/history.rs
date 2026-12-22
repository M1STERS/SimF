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
    /// Whether a part's settings changed since it was saved: settings are no step of
    /// undo, so the revision does not show it.
    settings_unsaved: bool,
    /// The last item id any state gave: an undone state gives none of them again.
    last_id: u64,
    /// The key of the last step, while further changes of that key merge into it
    /// (see [`Document::change_merging`]).
    merging: Option<String>,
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
            settings_unsaved: false,
            merging: None,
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
        self.settings_unsaved = false;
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
        self.saved != Some(self.revision) || self.settings_unsaved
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
        self.merging = None;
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

    /// Changes the schematic with `edit`, as [`Document::change`] does, but merged into
    /// the last step when that was a change of the same `key` (such as a part and one
    /// of its values) and nothing else has changed the schematic since: no other
    /// change, undo or redo. Turning a knob through many detents is then one step,
    /// which undo takes back as a whole. The step takes the new `label`. Each merged
    /// change is a new state (a new revision, unsaved), and one that brings the
    /// schematic back to where the step started, settings aside, leaves no step at all.
    /// Whether it changed anything.
    pub fn change_merging(
        &mut self,
        label: impl Into<String>,
        key: &str,
        edit: impl FnOnce(&mut Schematic),
    ) -> bool {
        if self.merging.as_deref() != Some(key) || self.undo.is_empty() {
            let changed = self.change(label, edit);
            if changed {
                self.merging = Some(key.to_string());
            }
            return changed;
        }
        let before = self.schematic.clone();
        edit(&mut self.schematic);
        self.last_id = self.last_id.max(self.schematic.last_id());
        if self.schematic == before {
            return false;
        }
        let step = self.undo.last_mut().expect("a step to merge into");
        // Settings are no step of undo: one changed since does not count.
        keep_settings(&self.schematic, &mut step.schematic);
        if self.schematic == step.schematic {
            // Back where the step started: that state, and its revision, again.
            self.revision = step.revision;
            self.undo.pop();
            self.merging = None;
        } else {
            step.label = label.into();
            self.revision = self.next_revision;
            self.next_revision += 1;
        }
        self.drop_missing_from_selection();
        true
    }

    /// Sets the settings of part `id` (an instrument's knobs) to `settings`. This is no
    /// step of undo, as a real instrument's knobs are not: it leaves the revision as it
    /// is (the netlist does not hold settings), and undo and redo keep every part's
    /// settings as they are. The schematic counts as changed until it is saved. Whether
    /// anything changed (`false` for a part that is not there).
    pub fn set_settings(
        &mut self,
        id: ItemId,
        settings: std::collections::BTreeMap<String, String>,
    ) -> bool {
        let Some(part) = self.schematic.part_mut(id) else {
            return false;
        };
        if part.settings == settings {
            return false;
        }
        part.settings = settings;
        self.settings_unsaved = true;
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
        self.merging = None;
        let current = Snapshot {
            label: previous.label.clone(),
            schematic: std::mem::replace(&mut self.schematic, previous.schematic),
            revision: self.revision,
        };
        keep_settings(&current.schematic, &mut self.schematic);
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
        self.merging = None;
        let current = Snapshot {
            label: next.label.clone(),
            schematic: std::mem::replace(&mut self.schematic, next.schematic),
            revision: self.revision,
        };
        keep_settings(&current.schematic, &mut self.schematic);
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

/// Gives the parts of `to` the settings their namesakes by id have in `from`: settings
/// are no step of undo, so a state undo or redo returns to keeps them as they are now.
fn keep_settings(from: &Schematic, to: &mut Schematic) {
    for part in &mut to.parts {
        if let Some(now) = from.part(part.id) {
            part.settings.clone_from(&now.settings);
        }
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

    /// A knob's detent: sets the title, as a merged change of `key`.
    fn turn(document: &mut Document, key: &str, value: &str) -> bool {
        document.change_merging(format!("set {key}"), key, |s| s.title = value.into())
    }

    fn steps(document: &mut Document) -> usize {
        let mut d = document.clone();
        let mut n = 0;
        while d.undo() {
            n += 1;
        }
        n
    }

    #[test]
    fn changes_of_one_key_in_a_row_are_one_step() {
        let mut d = Document::default();
        for v in ["1", "2", "3"] {
            assert!(turn(&mut d, "X2 frequency", v));
        }
        assert_eq!(steps(&mut d), 1);
        assert_eq!(d.undo_label(), Some("set X2 frequency"));
        let revision = d.revision();
        assert!(!turn(&mut d, "X2 frequency", "3"), "no change, no step");
        assert_eq!(d.revision(), revision);
        assert!(d.undo());
        assert_eq!(d.schematic().title, "");
        assert!(d.redo());
        assert_eq!(d.schematic().title, "3");
        // Each merged state is a new revision: what was drawn for the last is stale.
        assert!(turn(&mut d, "X2 amplitude", "4"));
        let before = d.revision();
        assert!(turn(&mut d, "X2 amplitude", "5"));
        assert_ne!(d.revision(), before);
        assert_eq!(steps(&mut d), 2, "another key is another step");
    }

    #[test]
    fn another_change_an_undo_or_a_redo_ends_the_merging() {
        let mut d = Document::default();
        turn(&mut d, "k", "1");
        wire(&mut d, 1);
        turn(&mut d, "k", "2");
        assert_eq!(steps(&mut d), 3);
        // Undone, then turned again: a new step from the state undo returned to.
        d.undo();
        turn(&mut d, "k", "3");
        assert_eq!(steps(&mut d), 3);
        assert_eq!(d.redo_label(), None);
        d.undo();
        assert_eq!(d.schematic().title, "1");
        d.redo();
        turn(&mut d, "k", "4");
        assert_eq!(steps(&mut d), 4, "a redo ends it too");
    }

    #[test]
    fn merged_changes_go_on_across_a_save_but_mark_the_document_unsaved() {
        let dir = std::env::temp_dir().join(format!("simf-schematic-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.simf");
        let mut d = Document::default();
        turn(&mut d, "k", "1");
        d.save_as(&path).unwrap();
        assert!(!d.is_dirty());
        turn(&mut d, "k", "2");
        assert!(d.is_dirty());
        assert_eq!(steps(&mut d), 1);
        d.undo();
        assert_eq!(d.schematic().title, "");
        assert!(d.is_dirty(), "neither the saved state");
        d.redo();
        assert!(d.is_dirty(), "nor this one");
        // Back to the saved value: the saved state's revision is not this one's.
        turn(&mut d, "k", "1");
        assert_eq!(d.schematic().title, "1");
        assert!(d.is_dirty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn turning_back_to_where_the_step_started_leaves_no_step() {
        let mut d = Document::default();
        wire(&mut d, 1);
        let start = d.revision();
        turn(&mut d, "k", "1");
        turn(&mut d, "k", "2");
        turn(&mut d, "k", "");
        assert_eq!(steps(&mut d), 1, "only the wire");
        assert_eq!(
            d.revision(),
            start,
            "the state, and so its revision, is the one before"
        );
        assert_eq!(d.undo_label(), Some("wire 1"));
        // Turning on starts a new step.
        turn(&mut d, "k", "5");
        assert_eq!(steps(&mut d), 2);
    }

    #[test]
    fn a_setting_changed_in_between_is_kept_and_leaves_no_step() {
        let part = Schematic::parse(
            "format = 1\n\n[[part]]\nname = \"X1\"\ncomponent = \"scope\"\nat = [0, 0]\n",
        )
        .unwrap();
        let mut d = Document::new(part);
        let id = d.schematic().part_named("X1").unwrap().id;
        let start = d.revision();
        turn(&mut d, "k", "1");
        let settings: std::collections::BTreeMap<_, _> =
            [("time".to_string(), "2m".to_string())].into();
        assert!(d.set_settings(id, settings.clone()));
        turn(&mut d, "k", "");
        assert_eq!(d.undo_label(), None, "nothing to take back");
        assert_eq!(d.revision(), start);
        assert_eq!(d.schematic().part(id).unwrap().settings, settings);
        assert!(d.is_dirty(), "the setting is not saved");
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
