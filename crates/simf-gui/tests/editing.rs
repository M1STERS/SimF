//! Editing in the window, driven headless with `egui_kittest` (no GPU): the pointer and
//! the keys as a person would use them.

use eframe::egui::{Event, Key, Modifiers, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::{SimfApp, Tool};
use simf_schematic::{Document, Element, Part, PartKind, Point, Rotation, copy_items};

fn harness(document: Document) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(
            |ui, app: &mut SimfApp| app.show(ui),
            SimfApp::new(document, Vec::new()),
        );
    h.run();
    h
}

/// A sheet with resistors at these points (pins at `(x, y)` and `(x, y + 4)`).
fn resistors(at: &[(i32, i32)]) -> Document {
    let mut document = Document::default();
    document.change("parts", |s| {
        for (k, &(x, y)) in at.iter().enumerate() {
            s.add_part(
                Part::new(
                    format!("R{}", k + 1),
                    PartKind::Element(Element::Resistor),
                    Point::new(x, y),
                )
                .with_value("1k"),
            );
        }
    });
    document
}

fn screen(h: &Harness<'_, SimfApp>, p: Point) -> Pos2 {
    let pos = h.state().screen_point(p).expect("the canvas was drawn");
    let canvas = h.state().canvas_rect().expect("the canvas was drawn");
    assert!(
        canvas.shrink(4.0).contains(pos),
        "{p} is off the canvas {canvas:?}"
    );
    pos
}

/// The text field showing `value`.
fn field<'h>(h: &'h Harness<'_, SimfApp>, value: &str) -> egui_kittest::Node<'h> {
    let value = value.to_string();
    h.get_by(move |n| {
        n.role() == eframe::egui::accesskit::Role::TextInput && n.value().as_deref() == Some(&value)
    })
}

/// A screen point a fraction of a grid unit from `p`.
fn near(h: &Harness<'_, SimfApp>, p: Point, dx: f32, dy: f32) -> Pos2 {
    let a = screen(h, p);
    let b = screen(h, p + Point::new(1, 1));
    a + Vec2::new((b.x - a.x) * dx, (b.y - a.y) * dy)
}

fn click_at(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.run();
    h.drag_at(pos);
    h.run();
    h.drop_at(pos);
    h.run();
}

fn click(h: &mut Harness<'_, SimfApp>, p: Point) {
    let pos = screen(h, p);
    click_at(h, pos);
}

/// A left drag from `from` to `to`, in steps.
fn drag(h: &mut Harness<'_, SimfApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run();
    h.drag_at(from);
    h.run();
    for k in 1..=4 {
        h.hover_at(from + (to - from) * (k as f32 / 4.0));
        h.run();
    }
    h.drop_at(to);
    h.run();
}

fn key(h: &mut Harness<'_, SimfApp>, key: Key) {
    h.key_press(key);
    h.run();
}

/// The text field that has the keyboard.
fn focused<'h>(h: &'h Harness<'_, SimfApp>) -> egui_kittest::Node<'h> {
    h.get_all_by_role(eframe::egui::accesskit::Role::TextInput)
        .find(|n| n.is_focused())
        .expect("a focused field")
}

fn right_click(h: &mut Harness<'_, SimfApp>, p: Point) {
    let pos = screen(h, p);
    h.hover_at(pos);
    h.run();
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: eframe::egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.run();
    }
}

fn netlist(h: &mut Harness<'_, SimfApp>) -> String {
    h.state_mut()
        .netlist_text()
        .unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn a_part_chosen_in_the_list_is_placed_where_the_sheet_is_clicked() {
    let mut h = harness(Document::default());
    h.get_by_label("R  Resistor").click();
    h.run();
    assert!(matches!(h.state().tool(), Tool::Place { .. }));
    // R turns the next one.
    key(&mut h, Key::R);
    click(&mut h, Point::new(5, 5));
    click(&mut h, Point::new(5, 12));
    let parts = &h.state().document().schematic().parts;
    assert_eq!(parts.len(), 2);
    assert_eq!(
        (parts[0].name.as_str(), parts[0].at),
        ("R1", Point::new(5, 5))
    );
    assert_eq!(parts[0].rotation, Rotation::R90);
    assert_eq!(
        (parts[1].name.as_str(), parts[1].value.as_str()),
        ("R2", "1k")
    );
    assert!(netlist(&mut h).contains("\nR1 "), "{}", netlist(&mut h));
    // Escape goes back to selecting; each part was one undo step.
    key(&mut h, Key::Escape);
    assert_eq!(h.state().tool(), &Tool::Select);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(h.state().document().schematic().parts.len(), 1);
}

#[test]
fn a_wire_drawn_between_two_pins_joins_them() {
    let mut h = harness(resistors(&[(0, 0), (10, -3)]));
    key(&mut h, Key::W);
    assert_eq!(h.state().tool(), &Tool::Wire);
    // From R1's lower pin, then to R2's upper pin: horizontal first, so a corner at
    // (10, 4)... which is R2's lower pin; flip with Space to go up first.
    click(&mut h, Point::new(0, 4));
    key(&mut h, Key::Space);
    click(&mut h, Point::new(10, -3));
    let wires: Vec<_> = h
        .state()
        .document()
        .schematic()
        .wires
        .iter()
        .map(|w| (w.from, w.to))
        .collect();
    assert_eq!(
        wires,
        [
            (Point::new(0, 4), Point::new(0, -3)),
            (Point::new(0, -3), Point::new(10, -3))
        ]
    );
    let text = netlist(&mut h);
    let node = |name: &str| {
        text.lines()
            .find(|l| l.starts_with(name))
            .unwrap()
            .split_whitespace()
            .nth(if name == "R1" { 2 } else { 1 })
            .unwrap()
            .to_string()
    };
    assert_eq!(node("R1"), node("R2"), "{text}");
    // The wire ended on the pin: the next click starts a new one.
    click(&mut h, Point::new(5, 6));
    assert_eq!(h.state().document().schematic().wires.len(), 2);
}

#[test]
fn escape_drops_the_wire_being_drawn_and_a_right_click_takes_back_a_segment() {
    let mut h = harness(Document::default());
    key(&mut h, Key::W);
    click(&mut h, Point::new(2, 2));
    click(&mut h, Point::new(8, 2));
    click(&mut h, Point::new(8, 6));
    assert_eq!(h.state().document().schematic().wires.len(), 2);
    // Right click: the last segment goes; the wire goes on from (8, 2).
    let pos = screen(&h, Point::new(8, 6));
    h.hover_at(pos);
    h.run();
    h.event(Event::PointerButton {
        pos,
        button: eframe::egui::PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.run();
    h.event(Event::PointerButton {
        pos,
        button: eframe::egui::PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run();
    assert_eq!(h.state().document().schematic().wires.len(), 1);
    // Escape ends it: the next click only starts a new one.
    key(&mut h, Key::Escape);
    assert_eq!(h.state().tool(), &Tool::Wire);
    click(&mut h, Point::new(20, 20));
    assert_eq!(h.state().document().schematic().wires.len(), 1);
    // Escape twice: back to selecting.
    key(&mut h, Key::Escape);
    key(&mut h, Key::Escape);
    assert_eq!(h.state().tool(), &Tool::Select);
}

#[test]
fn a_box_selects_and_delete_removes_and_undo_brings_back() {
    let mut h = harness(resistors(&[(0, 0), (6, 0), (30, 0)]));
    let from = near(&h, Point::new(-3, -3), 0.0, 0.0);
    let to = near(&h, Point::new(9, 6), 0.0, 0.0);
    drag(&mut h, from, to);
    assert_eq!(h.state().document().selection().len(), 2);
    key(&mut h, Key::Delete);
    let names: Vec<String> = h
        .state()
        .document()
        .schematic()
        .parts
        .iter()
        .map(|p| p.name.clone())
        .collect();
    assert_eq!(names, ["R3"]);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(h.state().document().schematic().parts.len(), 3);
}

#[test]
fn a_dragged_part_takes_its_wire_along() {
    let mut document = resistors(&[(0, 0)]);
    document.change("wire", |s| {
        s.add_wire(Point::new(0, 4), Point::new(6, 4));
    });
    let mut h = harness(document);
    // Grab the body (between its pins) and move it three grid units down.
    let from = near(&h, Point::new(0, 2), 0.0, 0.0);
    let to = near(&h, Point::new(0, 5), 0.0, 0.0);
    drag(&mut h, from, to);
    let s = h.state().document().schematic().clone();
    assert_eq!(s.parts[0].at, Point::new(0, 3));
    let wires: Vec<_> = s.wires.iter().map(|w| (w.from, w.to)).collect();
    // Square: a corner at the far end, so the wire still leaves the pin sideways.
    assert_eq!(
        wires,
        [
            (Point::new(6, 7), Point::new(6, 4)),
            (Point::new(6, 7), Point::new(0, 7))
        ]
    );
    // One undo step.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(
        h.state().document().schematic().parts[0].at,
        Point::new(0, 0)
    );
    assert_eq!(h.state().document().schematic().wires.len(), 1);
}

#[test]
fn a_clicked_part_turns_with_r_and_mirrors_with_m() {
    let mut h = harness(resistors(&[(0, 0)]));
    let body = near(&h, Point::new(0, 2), 0.0, 0.0);
    click_at(&mut h, body);
    assert_eq!(h.state().document().selection().len(), 1);
    key(&mut h, Key::R);
    let part = h.state().document().schematic().parts[0].clone();
    assert_eq!((part.rotation, part.mirror), (Rotation::R90, false));
    key(&mut h, Key::M);
    let part = h.state().document().schematic().parts[0].clone();
    assert_eq!((part.rotation, part.mirror), (Rotation::R270, true));
    // A click on empty sheet clears the selection: R then does nothing.
    click(&mut h, Point::new(2, 5));
    assert!(h.state().document().selection().is_empty());
    let revision = h.state().document().revision();
    key(&mut h, Key::R);
    assert_eq!(h.state().document().revision(), revision);
}

#[test]
fn a_copy_pastes_with_the_next_free_name() {
    let mut h = harness(resistors(&[(0, 0)]));
    let body = near(&h, Point::new(0, 2), 0.0, 0.0);
    click_at(&mut h, body);
    // Copy, then paste from the menu: where the pointer last was on the sheet.
    h.event(Event::Copy);
    h.run();
    h.hover_at(screen(&h, Point::new(3, -1)));
    h.run();
    h.get_by_label("Edit").click();
    h.run();
    h.get_by_label_contains("Paste").click();
    h.run();
    let parts = h.state().document().schematic().parts.clone();
    assert_eq!(parts.len(), 2);
    assert_eq!(
        (parts[1].name.as_str(), parts[1].at),
        ("R2", Point::new(3, -1))
    );
    // Pasting the system clipboard's text at the pointer.
    let text = copy_items(
        h.state().document().schematic(),
        &[parts[0].id].into_iter().collect(),
    )
    .unwrap();
    h.hover_at(screen(&h, Point::new(4, -2)));
    h.run();
    h.event(Event::Paste(text));
    h.run();
    let parts = &h.state().document().schematic().parts;
    assert_eq!(
        (parts[2].name.as_str(), parts[2].at),
        ("R3", Point::new(4, -2))
    );
    // The pasted part is selected.
    assert!(h.state().document().selection().contains(&parts[2].id));
}

#[test]
fn a_parameter_out_of_range_shows_the_netlists_message() {
    let mut document = Document::default();
    document.change("pot", |s| {
        s.add_part(
            Part::new(
                "X1",
                PartKind::Component("potentiometer".into()),
                Point::new(0, 0),
            )
            .with_parameter("position", "0.3"),
        );
    });
    let mut h = harness(document);
    let body = near(&h, Point::new(0, 2), 0.0, 0.0);
    click_at(&mut h, body);
    assert_eq!(h.state().document().selection().len(), 1);
    let message = "the parameter `position` of `potentiometer` must be at most 1, got 1.5";
    assert!(h.query_by_label_contains(message).is_none());

    // Type 1.5 over 0.3, and leave the field with Enter.
    field(&h, "0.3").focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    field(&h, "0.3").type_text("1.5");
    h.run();
    // While typing: shown under the field, and one-letter keys type, not edit.
    assert!(
        !h.query_all_by_label_contains(message)
            .collect::<Vec<_>>()
            .is_empty()
    );
    key(&mut h, Key::Enter);
    assert_eq!(
        h.state().document().schematic().parts[0].parameters["position"],
        "1.5"
    );
    // The netlist pane says so too.
    h.get_by_label_contains(&format!("error: part `X1`: {message}"));

    // Back in range: the messages go.
    field(&h, "1.5").focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    field(&h, "1.5").type_text("0.7");
    h.run();
    key(&mut h, Key::Enter);
    assert_eq!(
        h.state().document().schematic().parts[0].parameters["position"],
        "0.7"
    );
    assert!(h.query_by_label_contains("must be at most").is_none());
}

#[test]
fn one_letter_keys_type_into_a_field_instead_of_editing() {
    let mut h = harness(resistors(&[(0, 0)]));
    let body = near(&h, Point::new(0, 2), 0.0, 0.0);
    click_at(&mut h, body);
    // The name field: typing R and W there neither turns the part nor picks the wire.
    field(&h, "R1").focus();
    h.run();
    h.key_press(Key::R);
    field(&h, "R1").type_text("W");
    h.run();
    h.key_press(Key::W);
    h.run();
    assert_eq!(
        h.state().document().schematic().parts[0].rotation,
        Rotation::R0
    );
    assert_eq!(h.state().tool(), &Tool::Select);
    // A name that is not a resistor's is refused, with the netlist's message.
    field(&h, "R1W").focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    field(&h, "R1W").type_text("C9");
    h.run();
    h.get_by_label_contains("its name must start with R");
    key(&mut h, Key::Enter);
    assert_eq!(h.state().document().schematic().parts[0].name, "R1");
}

#[test]
fn a_label_is_named_where_it_is_placed() {
    let mut h = harness(resistors(&[(0, 0)]));
    key(&mut h, Key::L);
    click(&mut h, Point::new(0, 0));
    h.get_by_label("Net name:");
    // A bad name is said so and not placed; a good one is.
    focused(&h).type_text("a b");
    h.run();
    h.get_by_label_contains("label `a b`: a net name has no spaces");
    key(&mut h, Key::Enter);
    assert!(h.state().document().schematic().labels.is_empty());
    for _ in 0..3 {
        h.key_press(Key::Backspace);
        h.run();
    }
    focused(&h).type_text("vin");
    h.run();
    key(&mut h, Key::Enter);
    let labels = &h.state().document().schematic().labels;
    assert_eq!(labels.len(), 1);
    assert_eq!(
        (labels[0].name.as_str(), labels[0].at),
        ("vin", Point::new(0, 0))
    );
    assert!(netlist(&mut h).contains("R1 vin "), "{}", netlist(&mut h));
}

#[test]
fn a_segment_along_a_wire_ends_there_and_takes_back_nothing() {
    let mut document = Document::default();
    document.change("wire", |s| {
        s.add_wire(Point::new(0, 2), Point::new(10, 2));
    });
    let mut h = harness(document);
    key(&mut h, Key::W);
    // Along the wire that is there: nothing changes, and the wire ends on it...
    click(&mut h, Point::new(2, 2));
    click(&mut h, Point::new(6, 2));
    let revision = h.state().document().revision();
    // ...so a right click has no segment to take back: it leaves the tool, and what
    // was drawn before stays.
    right_click(&mut h, Point::new(6, 2));
    assert_eq!(h.state().document().schematic().wires.len(), 1);
    assert_eq!(h.state().document().revision(), revision);
    assert_eq!(h.state().tool(), &Tool::Select);
}

#[test]
fn escape_in_a_field_leaves_it_unchanged_and_keeps_the_selection() {
    let mut h = harness(resistors(&[(0, 0)]));
    let body = near(&h, Point::new(0, 2), 0.0, 0.0);
    click_at(&mut h, body);
    field(&h, "R1").focus();
    h.run();
    field(&h, "R1").type_text("0");
    h.run();
    let revision = h.state().document().revision();
    key(&mut h, Key::Escape);
    assert_eq!(h.state().document().schematic().parts[0].name, "R1");
    assert_eq!(h.state().document().revision(), revision);
    assert_eq!(h.state().document().selection().len(), 1);
    // The field shows the name again; a second Escape clears the selection.
    field(&h, "R1");
    key(&mut h, Key::Escape);
    assert!(h.state().document().selection().is_empty());
}

#[test]
fn four_turns_give_a_group_back() {
    let mut h = harness(resistors(&[(0, 0), (3, 0)]));
    let start = h.state().document().schematic().clone();
    let from = near(&h, Point::new(-3, -3), 0.0, 0.0);
    let to = near(&h, Point::new(5, 6), 0.0, 0.0);
    drag(&mut h, from, to);
    assert_eq!(h.state().document().selection().len(), 2);
    for k in 1..=4 {
        key(&mut h, Key::R);
        assert_eq!(
            h.state().document().schematic() == &start,
            k == 4,
            "turn {k}"
        );
    }
}
