//! Editing on the canvas: the tools, what the pointer and the keys do with them, and
//! what is drawn while an edit is under way (the part being placed, the wire being
//! drawn, the selection box, the items being moved).
//!
//! Every change goes through `simf_schematic`'s editing functions inside one
//! [`Document::change`], so each is one undo step.

use std::collections::BTreeSet;

use eframe::egui::{self, Key, Modifiers, PointerButton, Pos2, Response};
use simf_schematic::{
    Catalog, Document, ItemId, LabelPlace, Part, PartKind, Pivot, Point, Rotation, Schematic,
    TagBoxes, TextSize, add_wire, all_items, copy_items, delete_items, hit_drawn,
    is_connection_point, items_in, label_name_problem, label_places, mirror_items, move_items,
    paste, place_part, plain_way, rotate_items_about, route, turn_pivot,
};

/// How near the pointer must be to an item to click it, in pixels.
const CLICK_PIXELS: f32 = 6.0;

/// Why a click draws no wire.
const NO_WAY: &str = "No wire drawn: no way there is clear of other pins and wires. Click \
                      nearer points on the way, or move the parts apart";

/// What a click on the sheet does.
#[derive(Debug, Clone, PartialEq)]
pub enum Tool {
    /// Selects and moves items.
    Select,
    /// Places parts of one kind, each click one more.
    Place {
        /// The kind of part.
        kind: PartKind,
        /// How the next one is turned.
        rotation: Rotation,
        /// Whether the next one is mirrored.
        mirror: bool,
    },
    /// Draws wires.
    Wire,
    /// Places net labels.
    Label,
    /// Places titles and notes.
    Text,
    /// Places grounds.
    Ground,
    /// Places junctions.
    Junction,
    /// Places probes: a voltage probe on a wire, a current probe on the end of a pin.
    Probe,
}

impl Tool {
    /// Its name on the toolbar.
    pub fn name(&self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Place { .. } => "Place",
            Tool::Wire => "Wire",
            Tool::Label => "Label",
            Tool::Text => "Text",
            Tool::Ground => "Ground",
            Tool::Junction => "Junction",
            Tool::Probe => "Probe",
        }
    }

    /// What to do with it, short enough for the status row ([`Tool::hint`] says all).
    pub fn short_hint(&self) -> &'static str {
        match self {
            Tool::Select => "Click selects, drag moves",
            Tool::Place { .. } => "Click to place; R turns",
            Tool::Wire => "Click corners; Esc ends",
            Tool::Label | Tool::Text => "Click where it goes",
            Tool::Ground => "Click to place a ground",
            Tool::Junction => "Click where wires cross",
            Tool::Probe => "Click a wire or a pin",
        }
    }

    /// What to do with it, in full: the tools' tooltips, and the status row where it fits.
    pub fn hint(&self) -> &'static str {
        match self {
            Tool::Select => {
                "Click to select (Shift adds), drag to move, drag on empty sheet to select a box"
            }
            Tool::Place { .. } => "Click to place; R turns, M mirrors; Esc stops",
            Tool::Wire => {
                "Click to start and at each corner; a click on a connection, a double click or \
                 Esc ends; it goes round what it would connect to; Space flips the corner; right \
                 click takes back the last segment"
            }
            Tool::Label => {
                "Click where the label goes, then type its name and press Enter; R turns it"
            }
            Tool::Text => {
                "Click where the text starts, then type it and press Enter: a title or a note, which \
                 connects nothing"
            }
            Tool::Ground => "Click to place a ground",
            Tool::Junction => "Click to place a junction (it connects wires that cross)",
            Tool::Probe => {
                "Click a wire for a voltage probe, the end of a pin for a current probe; \
                 Alt+click plots without placing one"
            }
        }
    }
}

/// What a drag with the primary button is doing.
#[derive(Debug, Clone, PartialEq)]
enum Drag {
    /// Selecting what lies inside a box from this point of the sheet.
    Box { from: [f32; 2] },
    /// Moving these items, from this grid point.
    Move { from: Point, ids: BTreeSet<ItemId> },
}

/// A label being named, or a text being typed.
#[derive(Debug, Clone, PartialEq)]
struct Draft {
    at: Point,
    name: String,
    /// Whether its field still has to take the keyboard.
    focus: bool,
}

/// The wire being drawn: where it started and its corners so far, each with the
/// document revision its segments left (so a right click takes back only its own).
#[derive(Debug, Clone, Default, PartialEq)]
struct WireDraft {
    points: Vec<Point>,
    revisions: Vec<u64>,
    /// The way last found from the last point, kept while the pointer stays on its grid
    /// point.
    way: Option<Way>,
}

/// A way a wire may take, and what it was found for. (A change to the document ends the wire
/// under way, and this with it.)
#[derive(Debug, Clone, PartialEq)]
struct Way {
    to: Point,
    vertical_first: bool,
    /// Its ends and corners; when no way is clear, the plain ones.
    points: Vec<Point>,
    clear: bool,
}

/// What is drawn over the schematic while an edit is under way.
#[derive(Debug, Default)]
pub struct Overlay {
    /// The schematic as it would be: the items being moved, where they are now.
    pub moved: Option<Schematic>,
    /// The part about to be placed, where it would go.
    pub ghost: Option<Part>,
    /// The wire about to be drawn.
    pub wire: Vec<(Point, Point)>,
    /// Whether it cannot be drawn: it would connect what lies on its way.
    pub blocked: bool,
    /// The selection box, on the sheet.
    pub area: Option<([f32; 2], [f32; 2])>,
    /// The label about to be placed: where it would be drawn, and its name so far.
    pub label: Option<(LabelPlace, String)>,
    /// The text about to be placed: where it starts, and what it says so far.
    pub text: Option<(Point, String)>,
    /// The point a label, text, ground or junction would go.
    pub spot: Option<Point>,
}

/// The editing state of the window.
#[derive(Debug)]
pub struct Editor {
    /// The tool clicks use.
    pub tool: Tool,
    drag: Option<Drag>,
    wire: WireDraft,
    /// The wire's corner: horizontal first, unless flipped with Space.
    vertical_first: bool,
    /// The way the next label goes, once turned (`None`: whichever is free), and the way
    /// it was last drawn.
    label_facing: Option<Rotation>,
    label_drawn: Rotation,
    label: Option<Draft>,
    text: Option<Draft>,
    /// A text whose typing another tool ended, until the canvas places it.
    ended_text: Option<Draft>,
    /// The pivot of the last turn: the selection it turned and the revision it left.
    pivot: Option<(BTreeSet<ItemId>, u64, Pivot)>,
    /// What Copy put there, for Paste from the menu (the keys use the system's).
    clipboard: Option<String>,
    /// The grid point under the pointer, when it is over the sheet.
    pointer: Option<Point>,
    /// The last grid point the pointer was over, where Paste from the menu puts things.
    last_pointer: Option<Point>,
    /// Whether a text field had the keyboard at the end of the last frame (an Escape
    /// takes it away before the keys are read).
    field_had_keyboard: bool,
    /// Where on the sheet the last Alt+click was, until the window plots what is there.
    probe: Option<[f32; 2]>,
    /// Where the Probe tool last clicked, until the window places a probe there.
    place_probe: Option<[f32; 2]>,
    /// The probe or meter double-clicked, until the window plots what it reads.
    plot_probe: Option<ItemId>,
    /// Where the canvas drew probes' tags last frame, for clicks to find them by.
    tag_boxes: TagBoxes,
    /// A message for the status line.
    pub message: Option<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            tool: Tool::Select,
            drag: None,
            wire: WireDraft::default(),
            vertical_first: false,
            label_facing: None,
            label_drawn: Rotation::R0,
            label: None,
            text: None,
            ended_text: None,
            pivot: None,
            clipboard: None,
            pointer: None,
            last_pointer: None,
            field_had_keyboard: false,
            probe: None,
            place_probe: None,
            plot_probe: None,
            message: None,
            tag_boxes: TagBoxes::new(),
        }
    }
}

/// The nearest grid point to a point of the sheet.
fn snap(p: [f32; 2]) -> Point {
    Point::new(p[0].round() as i32, p[1].round() as i32)
}

impl Editor {
    /// Where the canvas drew probes' tags last frame, in grid units of the sheet.
    pub fn tag_boxes(&self) -> &TagBoxes {
        &self.tag_boxes
    }

    /// Keeps where the canvas drew probes' tags this frame.
    pub(crate) fn set_tag_boxes(&mut self, boxes: TagBoxes) {
        self.tag_boxes = boxes;
    }

    /// Takes up `tool`, dropping whatever the last one was doing, but for a text that has
    /// words: that is placed.
    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.drag = None;
        self.wire = WireDraft::default();
        self.label = None;
        if let Some(draft) = self.text.take() {
            self.ended_text = Some(draft);
        }
        self.label_facing = None;
    }

    /// Escape: ends what is under way, or goes back to selecting, or clears the
    /// selection.
    pub fn escape(&mut self, document: &mut Document) {
        if self.naming() {
            self.label = None;
            self.text = None;
        } else if self.drag.is_some() {
            self.drag = None;
        } else if !self.wire.points.is_empty() {
            self.wire = WireDraft::default();
        } else if self.tool != Tool::Select {
            self.set_tool(Tool::Select);
        } else {
            document.clear_selection();
        }
    }

    /// Whether a label's name or a text is being typed (its field has the keyboard).
    pub fn naming(&self) -> bool {
        self.label.is_some() || self.text.is_some()
    }

    /// Turns the part or the label being placed, or the selection, a quarter turn.
    pub fn rotate(&mut self, document: &mut Document, catalog: &Catalog) {
        if let Tool::Place { rotation, .. } = &mut self.tool {
            *rotation = rotation.next();
            return;
        }
        if self.tool == Tool::Label {
            self.label_facing = Some(self.label_drawn.next());
            return;
        }
        let ids = document.selection().clone();
        if ids.is_empty() {
            return;
        }
        // The same items turned again turn about the same point, so that four turns
        // give them back.
        let pivot = match &self.pivot {
            Some((turned, revision, pivot))
                if *turned == ids && *revision == document.revision() =>
            {
                *pivot
            }
            _ => match turn_pivot(document.schematic(), catalog, &ids) {
                Some(pivot) => pivot,
                None => return,
            },
        };
        if document.change("Rotate", |s| {
            rotate_items_about(s, catalog, &ids, pivot);
        }) {
            self.pivot = Some((ids, document.revision(), pivot));
        }
    }

    /// Mirrors the part or the label being placed, or the selection.
    pub fn mirror(&mut self, document: &mut Document, catalog: &Catalog) {
        if let Tool::Place {
            mirror, rotation, ..
        } = &mut self.tool
        {
            // As on the sheet: left and right swap whatever the turn.
            *mirror = !*mirror;
            *rotation = rotation.reversed();
            return;
        }
        if self.tool == Tool::Label {
            self.label_facing = Some(match self.label_drawn {
                Rotation::R0 => Rotation::R180,
                Rotation::R180 => Rotation::R0,
                up_or_down => up_or_down,
            });
            return;
        }
        let ids = document.selection().clone();
        document.change("Mirror", |s| {
            mirror_items(s, catalog, &ids);
        });
    }

    /// Deletes the selection.
    pub fn delete(&mut self, document: &mut Document) {
        let ids = document.selection().clone();
        document.change("Delete", |s| {
            delete_items(s, &ids);
        });
    }

    /// Selects every item.
    pub fn select_all(&mut self, document: &mut Document) {
        let ids = all_items(document.schematic());
        document.select(ids);
    }

    /// The selection as clipboard text, kept for Paste too; `None` when nothing is
    /// selected.
    pub fn copy(&mut self, document: &Document) -> Option<String> {
        let text = copy_items(document.schematic(), document.selection())?;
        self.clipboard = Some(text.clone());
        Some(text)
    }

    /// Copies the selection and deletes it.
    pub fn cut(&mut self, document: &mut Document) -> Option<String> {
        let text = self.copy(document)?;
        self.delete(document);
        Some(text)
    }

    /// Whether Paste from the menu has something.
    pub fn can_paste(&self) -> bool {
        self.clipboard.is_some()
    }

    /// Pastes `text` (the system clipboard's), or what Copy kept, with its top left
    /// corner at the pointer, or where the pointer last was on the sheet (at (2, 2)
    /// when it never was); selects it.
    pub fn paste(&mut self, document: &mut Document, text: Option<&str>) {
        let Some(text) = text.map(str::to_string).or_else(|| self.clipboard.clone()) else {
            return;
        };
        let at = self
            .pointer
            .or(self.last_pointer)
            .unwrap_or(Point::new(2, 2));
        let mut result = Ok(Vec::new());
        document.change("Paste", |s| result = paste(s, &text, at));
        match result {
            Ok(added) => {
                document.select(added);
                self.message = None;
            }
            Err(e) => {
                self.message = Some(format!(
                    "Nothing to paste: the clipboard holds no SimF items ({e})"
                ));
            }
        }
    }

    /// Reads the keys that work on the sheet. One-letter keys do nothing while a text
    /// field has the keyboard, and Escape is the field's (it leaves the field) but for
    /// a new label's name or a new text, which it drops.
    pub fn keys(&mut self, ctx: &egui::Context, document: &mut Document, catalog: &Catalog) {
        let field = ctx.text_edit_focused() || self.field_had_keyboard;
        let in_field = field && !self.naming();
        let typing = field || self.naming();
        if !in_field && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.escape(document);
        }
        if typing {
            return;
        }
        let pressed =
            |modifiers: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::NONE, Key::R) {
            self.rotate(document, catalog);
        }
        if pressed(Modifiers::NONE, Key::M) {
            self.mirror(document, catalog);
        }
        if pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace) {
            self.delete(document);
        }
        if pressed(Modifiers::NONE, Key::W) {
            self.set_tool(Tool::Wire);
        }
        if pressed(Modifiers::NONE, Key::L) {
            self.set_tool(Tool::Label);
        }
        if pressed(Modifiers::NONE, Key::T) {
            self.set_tool(Tool::Text);
        }
        if pressed(Modifiers::NONE, Key::G) {
            self.set_tool(Tool::Ground);
        }
        if pressed(Modifiers::NONE, Key::J) {
            self.set_tool(Tool::Junction);
        }
        if pressed(Modifiers::NONE, Key::S) {
            self.set_tool(Tool::Select);
        }
        if pressed(Modifiers::NONE, Key::P) {
            self.set_tool(Tool::Probe);
        }
        if self.tool == Tool::Wire && pressed(Modifiers::NONE, Key::Space) {
            self.vertical_first = !self.vertical_first;
        }
        if pressed(Modifiers::COMMAND, Key::A) {
            self.select_all(document);
        }
        // Copy, cut and paste arrive as events (with the system clipboard's text).
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Copy => {
                    if let Some(text) = self.copy(document) {
                        ctx.copy_text(text);
                    }
                }
                egui::Event::Cut => {
                    if let Some(text) = self.cut(document) {
                        ctx.copy_text(text);
                    }
                }
                egui::Event::Paste(text) => self.paste(document, Some(&text)),
                _ => {}
            }
        }
    }

    /// Where the last Alt+click was on the sheet, once: the window plots what is there.
    pub fn take_probe(&mut self) -> Option<[f32; 2]> {
        self.probe.take()
    }

    /// Where the Probe tool last clicked on the sheet, once: the window places a probe
    /// there.
    pub fn take_place_probe(&mut self) -> Option<[f32; 2]> {
        self.place_probe.take()
    }

    /// The probe or meter last double-clicked, once: the window plots what it reads.
    pub fn take_plot_probe(&mut self) -> Option<ItemId> {
        self.plot_probe.take()
    }

    /// Notes, once the frame is drawn, whether a text field has the keyboard.
    pub fn frame_end(&mut self, ctx: &egui::Context) {
        self.field_had_keyboard = ctx.text_edit_focused();
    }

    /// Whether the pointer pans the sheet: a middle or right drag, or a left one with
    /// Space held (not while drawing a wire, where Space flips the corner).
    pub fn pans(&self, response: &Response, ui: &egui::Ui) -> bool {
        response.dragged_by(PointerButton::Middle)
            || (response.dragged_by(PointerButton::Secondary) && self.tool == Tool::Select)
            || (response.dragged_by(PointerButton::Primary)
                && self.drag.is_none()
                && self.tool != Tool::Wire
                && ui.input(|i| i.key_down(Key::Space)))
    }

    /// Handles the pointer on the sheet. `to_sheet` takes a screen position to the
    /// sheet; `scale` is pixels per grid unit.
    pub fn pointer(
        &mut self,
        ui: &egui::Ui,
        response: &Response,
        to_sheet: impl Fn(Pos2) -> [f32; 2],
        scale: f32,
        document: &mut Document,
        catalog: &Catalog,
    ) -> Overlay {
        let mut overlay = Overlay::default();
        let tolerance = CLICK_PIXELS / scale;
        let hover = response.hover_pos().map(&to_sheet);
        self.pointer = hover
            .map(snap)
            .or(self.pointer.filter(|_| self.drag.is_some()));
        if self.pointer.is_some() {
            self.last_pointer = self.pointer;
        }
        let shift = ui.input(|i| i.modifiers.shift);
        let space = ui.input(|i| i.key_down(Key::Space));

        // A wire under way that someone else's change (undo, the panel) overtook ends.
        if self
            .wire
            .revisions
            .last()
            .is_some_and(|&r| r != document.revision())
        {
            self.wire = WireDraft::default();
        }

        // Alt and a click with any tool plots what is there, placing nothing.
        let alt = ui.input(|i| i.modifiers.alt);
        if response.clicked() && alt {
            self.probe = response.interact_pointer_pos().map(&to_sheet);
            return overlay;
        }
        // A double click on a probe or a meter (selecting, or probing) plots what it
        // reads.
        if response.double_clicked()
            && matches!(self.tool, Tool::Select | Tool::Probe)
            && let Some(at) = response.interact_pointer_pos().map(&to_sheet)
            && let Some(id) = hit_drawn(
                document.schematic(),
                catalog,
                at,
                tolerance,
                &self.tag_boxes,
            )
            .filter(|&id| plots(document.schematic(), catalog, id))
        {
            self.plot_probe = Some(id);
            return overlay;
        }

        match self.tool.clone() {
            Tool::Probe => {
                if response.clicked() {
                    self.place_probe = response.interact_pointer_pos().map(&to_sheet);
                }
                overlay.spot = self.pointer;
            }
            Tool::Select => {
                if response.drag_started_by(PointerButton::Primary) && !space {
                    let origin = ui
                        .input(|i| i.pointer.press_origin())
                        .map(&to_sheet)
                        .unwrap_or_default();
                    match hit_drawn(
                        document.schematic(),
                        catalog,
                        origin,
                        tolerance,
                        &self.tag_boxes,
                    ) {
                        Some(id) => {
                            if !document.selection().contains(&id) {
                                if shift {
                                    let mut ids = document.selection().clone();
                                    ids.insert(id);
                                    document.select(ids);
                                } else {
                                    document.select([id]);
                                }
                            }
                            self.drag = Some(Drag::Move {
                                from: snap(origin),
                                ids: document.selection().clone(),
                            });
                        }
                        None => self.drag = Some(Drag::Box { from: origin }),
                    }
                }
                let now = response
                    .interact_pointer_pos()
                    .or(response.hover_pos())
                    .map(&to_sheet);
                match (&self.drag, now) {
                    (Some(Drag::Move { from, ids }), Some(now)) => {
                        let delta = snap(now) - *from;
                        if response.drag_stopped() {
                            let ids = ids.clone();
                            document.change("Move", |s| {
                                move_items(s, catalog, &ids, delta);
                            });
                            self.drag = None;
                        } else {
                            let mut moved = document.schematic().clone();
                            move_items(&mut moved, catalog, ids, delta);
                            overlay.moved = Some(moved);
                        }
                    }
                    (Some(Drag::Box { from }), Some(now)) => {
                        if response.drag_stopped() {
                            let found = items_in(document.schematic(), catalog, *from, now);
                            if shift {
                                let mut ids = document.selection().clone();
                                ids.extend(found);
                                document.select(ids);
                            } else {
                                document.select(found);
                            }
                            self.drag = None;
                        } else {
                            overlay.area = Some((*from, now));
                        }
                    }
                    _ => {
                        if response.drag_stopped() {
                            self.drag = None;
                        }
                    }
                }
                if response.clicked() {
                    let at = response.interact_pointer_pos().map(&to_sheet);
                    let found = at.and_then(|at| {
                        hit_drawn(
                            document.schematic(),
                            catalog,
                            at,
                            tolerance,
                            &self.tag_boxes,
                        )
                    });
                    match (found, shift) {
                        (Some(id), true) => {
                            let mut ids = document.selection().clone();
                            if !ids.remove(&id) {
                                ids.insert(id);
                            }
                            document.select(ids);
                        }
                        (Some(id), false) => document.select([id]),
                        (None, true) => {}
                        (None, false) => document.clear_selection(),
                    }
                }
            }
            Tool::Place {
                kind,
                rotation,
                mirror,
            } => {
                let new_name = |document: &Document| {
                    document
                        .schematic()
                        .free_name(&simf_schematic::name_prefix(&kind, catalog), &kind)
                };
                if let Some(at) = self.pointer {
                    overlay.ghost = Some(
                        Part::new(new_name(document), kind.clone(), at).turned(rotation, mirror),
                    );
                }
                if response.clicked()
                    && let Some(at) = response.interact_pointer_pos().map(&to_sheet).map(snap)
                {
                    let mut placed = None;
                    let label = format!("Place {}", new_name(document));
                    document.change(label, |s| {
                        placed = Some(place_part(s, catalog, kind.clone(), at, rotation, mirror));
                    });
                    if let Some(id) = placed {
                        document.select([id]);
                    }
                }
                if response.secondary_clicked() {
                    self.set_tool(Tool::Select);
                }
            }
            Tool::Wire => {
                if let Some(at) = self.pointer {
                    let (way, clear) = self.wire_way(at, document, catalog);
                    overlay.wire = way.windows(2).map(|w| (w[0], w[1])).collect();
                    overlay.blocked = !clear;
                }
                if response.double_clicked() {
                    // Its first click already drew up to here.
                    self.wire = WireDraft::default();
                } else if response.clicked()
                    && let Some(at) = response.interact_pointer_pos().map(&to_sheet).map(snap)
                {
                    self.wire_click(at, document, catalog);
                } else if response.secondary_clicked() {
                    self.wire_back(document);
                }
                overlay.spot = self.pointer;
            }
            Tool::Label => {
                if response.clicked()
                    && self.label.is_none()
                    && let Some(at) = response.interact_pointer_pos().map(&to_sheet).map(snap)
                {
                    self.label = Some(Draft {
                        at,
                        name: String::new(),
                        focus: true,
                    });
                }
                let (at, name) = match &self.label {
                    Some(draft) => (Some(draft.at), draft.name.as_str()),
                    None => (self.pointer, ""),
                };
                overlay.spot = at;
                if let Some(at) = at {
                    let mut with = document.schematic().clone();
                    let id = with.add_label_facing(name, at, self.label_facing);
                    if let Some(place) = label_places(&with, catalog).remove(&id) {
                        self.label_drawn = place.facing;
                        overlay.label = Some((place, name.into()));
                    }
                }
            }
            Tool::Text => {
                if response.clicked()
                    && self.text.is_none()
                    && let Some(at) = response.interact_pointer_pos().map(&to_sheet).map(snap)
                {
                    self.text = Some(Draft {
                        at,
                        name: String::new(),
                        focus: true,
                    });
                }
                if response.secondary_clicked() {
                    self.set_tool(Tool::Select);
                }
                match &self.text {
                    Some(draft) => {
                        overlay.spot = Some(draft.at);
                        overlay.text = Some((draft.at, draft.name.clone()));
                    }
                    None => overlay.spot = self.pointer,
                }
            }
            Tool::Ground | Tool::Junction => {
                if response.clicked()
                    && let Some(at) = response.interact_pointer_pos().map(&to_sheet).map(snap)
                {
                    let ground = self.tool == Tool::Ground;
                    let mut added = None;
                    document.change(if ground { "Ground" } else { "Junction" }, |s| {
                        added = Some(if ground {
                            s.add_ground(at)
                        } else {
                            s.add_junction(at)
                        });
                    });
                    if let Some(id) = added {
                        document.select([id]);
                    }
                }
                overlay.spot = self.pointer;
            }
        }
        overlay
    }

    /// The way the wire takes from its last point to `at` (nothing before its first): the
    /// ends and the corners between them, and whether it is clear of what lies there.
    fn wire_way(
        &mut self,
        at: Point,
        document: &Document,
        catalog: &Catalog,
    ) -> (Vec<Point>, bool) {
        let Some(&last) = self.wire.points.last() else {
            return (Vec::new(), true);
        };
        let vertical_first = self.vertical_first;
        let kept = self.wire.way.as_ref().filter(|w| {
            (w.to, w.vertical_first) == (at, vertical_first) && w.points.first() == Some(&last)
        });
        if let Some(way) = kept {
            return (way.points.clone(), way.clear);
        }
        let found = route(document.schematic(), catalog, last, at, vertical_first);
        let clear = found.is_some();
        let points = found.unwrap_or_else(|| plain_way(last, at, vertical_first));
        self.wire.way = Some(Way {
            to: at,
            vertical_first,
            points: points.clone(),
            clear,
        });
        (points, clear)
    }

    /// Forgets the way found for the wire under way: the parts' pins may have moved.
    pub(crate) fn forget_way(&mut self) {
        self.wire.way = None;
    }

    /// A click with the wire tool at `at`: starts a wire, or draws up to `at` (ending
    /// there when something connects at `at`).
    fn wire_click(&mut self, at: Point, document: &mut Document, catalog: &Catalog) {
        let Some(&last) = self.wire.points.last() else {
            self.wire.points.push(at);
            self.wire.revisions.push(document.revision());
            return;
        };
        if at == last {
            return;
        }
        let ends_here = is_connection_point(document.schematic(), catalog, at);
        let (way, clear) = self.wire_way(at, document, catalog);
        if !clear {
            self.message = Some(NO_WAY.into());
            return;
        }
        if self.message.as_deref() == Some(NO_WAY) {
            self.message = None;
        }
        let changed = document.change("Wire", |s| {
            for leg in way.windows(2) {
                add_wire(s, leg[0], leg[1]);
            }
        });
        if ends_here {
            self.wire = WireDraft::default();
        } else if changed {
            self.wire.points.push(at);
            self.wire.revisions.push(document.revision());
        } else {
            // Nothing new (it lay along wires already there): no step to take back,
            // the wire goes on from `at`.
            *self.wire.points.last_mut().expect("a point") = at;
        }
    }

    /// A right click with the wire tool: takes back the last segment drawn, or stops.
    fn wire_back(&mut self, document: &mut Document) {
        if self.wire.points.len() > 1 && self.wire.revisions.last() == Some(&document.revision()) {
            document.undo();
            self.wire.points.pop();
            self.wire.revisions.pop();
            // The revision is that of the state before the segment: as recorded.
        } else if self.wire.points.is_empty() {
            self.set_tool(Tool::Select);
        } else {
            self.wire = WireDraft::default();
        }
    }

    /// The field where a new label's name is typed, at `screen` (the label's point on
    /// the screen). Enter places it, Escape drops it.
    pub fn label_field(
        &mut self,
        ctx: &egui::Context,
        screen: impl Fn(Point) -> Pos2,
        document: &mut Document,
    ) {
        let Some(draft) = &mut self.label else {
            return;
        };
        let mut done = None;
        egui::Area::new(egui::Id::unique("label name"))
            .fixed_pos(screen(draft.at) + egui::vec2(8.0, -28.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let label = ui.label("Net name:").id;
                    let field = ui
                        .add(
                            egui::TextEdit::singleline(&mut draft.name)
                                .id(egui::Id::unique("label name field"))
                                .desired_width(140.0),
                        )
                        .labelled_by(label);
                    if draft.focus {
                        field.request_focus();
                        draft.focus = false;
                    }
                    let problem = (!draft.name.is_empty())
                        .then(|| label_name_problem(&draft.name))
                        .flatten();
                    if let Some(problem) = &problem {
                        ui.colored_label(ui.visuals().error_fg_color, problem);
                    }
                    if field.lost_focus() {
                        let enter = ui.input(|i| i.key_pressed(Key::Enter));
                        done = Some(enter && problem.is_none() && !draft.name.is_empty());
                        if enter && !done.unwrap_or(false) {
                            // Keep typing: the name cannot be used.
                            draft.focus = true;
                            done = None;
                        }
                    }
                });
            });
        match done {
            Some(true) => {
                let draft = self.label.take().expect("a draft");
                let facing = self.label_facing.take();
                let mut added = None;
                document.change("Label", |s| {
                    added = Some(s.add_label_facing(draft.name, draft.at, facing));
                });
                if let Some(id) = added {
                    document.select([id]);
                }
            }
            Some(false) => self.label = None,
            None => {}
        }
    }

    /// The field where a new text is typed, at `screen` (where it starts on the screen).
    /// Enter places it, Escape drops it, and so does leaving it empty.
    pub fn text_field(
        &mut self,
        ctx: &egui::Context,
        screen: impl Fn(Point) -> Pos2,
        document: &mut Document,
    ) {
        if self.ended_text.is_some() {
            self.place_text(document);
        }
        let Some(draft) = &mut self.text else {
            return;
        };
        let mut done = false;
        egui::Area::new(egui::Id::unique("sheet text"))
            .fixed_pos(screen(draft.at) + egui::vec2(0.0, -40.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let label = ui.label("Text:").id;
                    let field = ui
                        .add(
                            egui::TextEdit::singleline(&mut draft.name)
                                .id(egui::Id::unique("sheet text field"))
                                .desired_width(220.0),
                        )
                        .labelled_by(label);
                    if draft.focus {
                        field.request_focus();
                        draft.focus = false;
                    }
                    if field.lost_focus() {
                        // What was typed is kept when the click that ends it is elsewhere;
                        // only Escape drops it (before it gets here).
                        done = true;
                    }
                });
            });
        if done {
            self.place_text(document);
        }
    }

    /// Ends the typing of a new text, if one is being typed: places and selects it, unless it
    /// has no words.
    pub fn place_text(&mut self, document: &mut Document) {
        let Some(draft) = self.ended_text.take().or_else(|| self.text.take()) else {
            return;
        };
        if draft.name.trim().is_empty() {
            return;
        }
        let mut added = None;
        document.change("Text", |s| {
            added = Some(s.add_text(draft.name, draft.at, TextSize::Normal));
        });
        if let Some(id) = added {
            document.select([id]);
        }
    }
}

/// Whether a double click on item `id` plots what it reads: a probe, or a meter (a
/// component with an `[instrument]`).
fn plots(schematic: &Schematic, catalog: &Catalog, id: ItemId) -> bool {
    if schematic.probe(id).is_some() {
        return true;
    }
    match schematic.part(id).map(|p| &p.kind) {
        Some(PartKind::Component(name)) => catalog
            .component(name)
            .is_ok_and(|def| def.instrument.is_some()),
        _ => false,
    }
}
