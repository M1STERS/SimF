//! Editing in the window, driven headless with `egui_kittest` (no GPU): the pointer and
//! the keys as a person would use them.

use eframe::egui::{Event, Key, Modifiers, Pos2, Rect, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::{SimfApp, Tool};
use simf_schematic::{
    Catalog, Document, Element, Part, PartKind, Point, Rotation, Shape, copy_items, place_f,
};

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
    h.get_by_label("Resistor").click();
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
    // From R1's lower pin to R2's upper pin. Both plain ways pass another pin: across
    // first, R2's lower one at (10, 1) on the way up; up first, R1's own upper one.
    click(&mut h, Point::new(0, 4));
    key(&mut h, Key::Space);
    click(&mut h, Point::new(10, -3));
    let drawn = h.state().document().schematic().wires.len();
    assert!(drawn >= 3, "{drawn}");
    let text = netlist(&mut h);
    let node = |name: &str, pin: usize| {
        let line = text.lines().find(|l| l.starts_with(name)).unwrap();
        line.split_whitespace().nth(pin).unwrap().to_string()
    };
    assert_eq!(node("R1", 2), node("R2", 1), "{text}");
    assert_ne!(node("R1", 1), node("R1", 2), "{text}");
    assert_ne!(node("R2", 1), node("R2", 2), "{text}");
    // The wire ended on the pin: the next click starts a new one.
    click(&mut h, Point::new(5, 6));
    assert_eq!(h.state().document().schematic().wires.len(), drawn);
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
    // Messages says so too.
    h.get_by_label_contains(&format!("error: part X1: {}", message.replace('`', "")));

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
    // A name that cannot be a part's is refused, with the netlist's message.
    field(&h, "R1W").focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    field(&h, "R1W").type_text("9C");
    h.run();
    h.get_by_label_contains("a name is letters, digits and _");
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
    h.get_by_label_contains("label `a b`: a label has no spaces");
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
fn a_label_is_turned_before_it_is_placed_and_after() {
    let facing = |h: &Harness<'_, SimfApp>| {
        let s = h.state().document().schematic();
        s.labels[0].facing
    };
    let mut h = harness(resistors(&[(0, 0)]));
    // On the upper pin it goes up by itself; turned once, to the right.
    key(&mut h, Key::L);
    let pos = screen(&h, Point::new(0, 0));
    h.hover_at(pos);
    h.run();
    key(&mut h, Key::R);
    click(&mut h, Point::new(0, 0));
    focused(&h).type_text("vin");
    h.run();
    key(&mut h, Key::Enter);
    assert_eq!(facing(&h), Some(Rotation::R0));
    // The next one is free again.
    click(&mut h, Point::new(0, 4));
    focused(&h).type_text("out");
    h.run();
    key(&mut h, Key::Enter);
    let labels = &h.state().document().schematic().labels;
    assert_eq!((labels.len(), labels[1].facing), (2, None));
    // Selected (as it is once placed), R turns it on from the way it is drawn: down.
    key(&mut h, Key::S);
    let before = h.state().document().revision();
    key(&mut h, Key::R);
    let labels = &h.state().document().schematic().labels;
    assert_eq!(labels[1].facing, Some(Rotation::R180));
    assert_eq!(labels[1].at, Point::new(0, 4));
    assert_ne!(h.state().document().revision(), before);
}

#[test]
fn a_wire_past_other_pins_goes_round_them_in_one_step() {
    // From R1's upper pin to R3's, R2's between them on the straight line.
    let mut h = harness(resistors(&[(0, 0), (6, 0), (12, 0)]));
    key(&mut h, Key::W);
    click(&mut h, Point::new(0, 0));
    click(&mut h, Point::new(12, 0));
    let text = netlist(&mut h);
    let node = |name: &str| {
        let line = text.lines().find(|l| l.starts_with(name)).unwrap();
        line.split_whitespace().nth(1).unwrap().to_string()
    };
    assert_eq!(node("R1"), node("R3"), "{text}");
    assert_ne!(node("R1"), node("R2"), "{text}");
    // Several segments, drawn at once and undone at once.
    assert_eq!(h.state().document().schematic().wires.len(), 3);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert!(h.state().document().schematic().wires.is_empty());
}

#[test]
fn a_wire_with_no_clear_way_is_not_drawn_and_says_why() {
    let mut document = Document::default();
    document.change("walls", |s| {
        for (x, y) in [(9, 2), (7, 2), (8, 1), (8, 3)] {
            s.add_junction(Point::new(x, y));
        }
    });
    let mut h = harness(document);
    let revision = h.state().document().revision();
    key(&mut h, Key::W);
    click(&mut h, Point::new(2, 2));
    click(&mut h, Point::new(8, 2));
    assert_eq!(h.state().document().revision(), revision);
    assert!(h.state().document().schematic().wires.is_empty());
    h.get_by_label_contains("No wire drawn: no way there is clear");
    // It is still in hand: to a clear point it is drawn, and the message goes.
    click(&mut h, Point::new(2, 6));
    let wires = &h.state().document().schematic().wires;
    assert_eq!(
        (wires.len(), wires[0].from, wires[0].to),
        (1, Point::new(2, 2), Point::new(2, 6))
    );
    assert!(h.query_by_label_contains("No wire drawn").is_none());
}

#[test]
fn a_label_is_drawn_from_its_point_to_the_next_with_its_name_past_it() {
    use eframe::egui::Shape;
    // To the right (level), and two up side by side, whose names go upwards.
    let mut document = Document::default();
    document.change("labels", |s| {
        s.add_label("east", Point::new(12, 9));
        for (x, name) in [(2, "clock"), (3, "reset")] {
            s.add_wire(Point::new(x, 8), Point::new(x, 12));
            s.add_label(name, Point::new(x, 8));
        }
    });
    let h = harness(document);
    let grid = |x: f32, y: f32| {
        let (o, one) = (screen(&h, Point::new(0, 6)), screen(&h, Point::new(1, 7)));
        o + (one - o) * Vec2::new(x, y - 6.0)
    };
    let shapes: Vec<&Shape> = h.output().shapes.iter().map(|s| &s.shape).collect();
    let lead = |from: Pos2, to: Pos2| {
        shapes.iter().any(|s| match s {
            Shape::LineSegment { points, .. } => {
                points[0].distance(from) < 1.0 && points[1].distance(to) < 1.0
            }
            _ => false,
        })
    };
    assert!(lead(grid(12.0, 9.0), grid(13.0, 9.0)));
    assert!(lead(grid(2.0, 8.0), grid(2.0, 7.0)));
    let named = |name: &str| {
        let mut texts = shapes.iter().filter_map(|s| match s {
            Shape::Text(t) if t.galley.text() == name => Some(t),
            _ => None,
        });
        let text = texts.next_back().unwrap_or_else(|| panic!("no {name}"));
        text.visual_bounding_rect()
    };
    let east = named("east");
    assert!(east.left() > grid(13.0, 9.0).x && east.width() > east.height());
    assert!((east.center().y - grid(0.0, 9.0).y).abs() < 4.0);
    for (x, name) in [(2.0, "clock"), (3.0, "reset")] {
        let at = named(name);
        assert!(at.height() > at.width(), "{name}: {at:?}");
        assert!(at.bottom() < grid(x, 7.0).y, "{name}: {at:?}");
        assert!(
            (at.center().x - grid(x, 0.0).x).abs() < 4.0,
            "{name}: {at:?}"
        );
    }
}

#[test]
fn space_turns_the_corner_of_a_wire_the_pointer_rests_on() {
    let mut h = harness(Document::default());
    key(&mut h, Key::W);
    click(&mut h, Point::new(2, 2));
    let pos = screen(&h, Point::new(8, 6));
    h.hover_at(pos);
    h.run();
    key(&mut h, Key::Space);
    click(&mut h, Point::new(8, 6));
    let wires = &h.state().document().schematic().wires;
    let ends: Vec<_> = wires.iter().map(|w| (w.from, w.to)).collect();
    let corner = Point::new(2, 6);
    assert_eq!(
        ends,
        [(Point::new(2, 2), corner), (corner, Point::new(8, 6))]
    );
}

#[test]
fn a_turned_label_is_forgotten_with_its_tool() {
    let mut h = harness(resistors(&[(0, 0)]));
    key(&mut h, Key::L);
    key(&mut h, Key::R);
    key(&mut h, Key::S);
    key(&mut h, Key::L);
    click(&mut h, Point::new(0, 0));
    focused(&h).type_text("vin");
    h.run();
    key(&mut h, Key::Enter);
    let labels = &h.state().document().schematic().labels;
    assert_eq!((labels.len(), labels[0].facing), (1, None));
}

#[test]
fn a_fitted_sheet_shows_the_whole_of_its_labels() {
    // At the right edge of the drawing, a name longer than the room left round it.
    let mut document = resistors(&[(0, 0)]);
    let name = "a_rather_long_net_name_to_read";
    document.change("label", |s| {
        s.add_wire(Point::new(0, 0), Point::new(4, 0));
        s.add_label(name, Point::new(4, 0));
    });
    let places = {
        let catalog = simf_schematic::Catalog::new(Vec::new());
        simf_schematic::label_places(document.schematic(), &catalog)
    };
    let (_, high) = places.values().next().unwrap().area();
    assert!(high[0] > 15.0, "to the right: {high:?}");
    let mut h = harness(document);
    key(&mut h, Key::F);
    screen(&h, Point::new(high[0].ceil() as i32, 0));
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
    let to = near(&h, Point::new(4, 5), 0.0, 0.0);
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

#[test]
fn a_component_is_called_by_its_title_on_the_sheet() {
    let mut document = Document::default();
    document.change("parts", |s| {
        let meter = PartKind::Component("dc_voltmeter".into());
        s.add_part(Part::new("VM1", meter, Point::new(0, 0)));
        s.add_part(Part::new(
            "X9",
            PartKind::Component("push_button".into()),
            Point::new(12, 0),
        ));
    });
    let mut h = harness(document);
    let written = |h: &Harness<'_, SimfApp>, text: &str| {
        let canvas = h.state().canvas_rect().unwrap();
        h.output().shapes.iter().any(|s| match &s.shape {
            eframe::egui::Shape::Text(t) => t.galley.text() == text && canvas.contains(t.pos),
            _ => false,
        })
    };
    assert!(written(&h, "DC voltmeter") && written(&h, "Push button"));
    assert!(!written(&h, "dc_voltmeter") && !written(&h, "push_button"));
    // The file's name is in the property pane, and in the file.
    let body = near(&h, Point::new(12, 2), 0.0, 0.0);
    click_at(&mut h, body);
    h.get_by_label_contains("push_button");
    let text = h.state().document().schematic().to_file_text();
    assert!(text.contains("component = \"push_button\""), "{text}");
}

/// The names round a chip or a board, at the zoom a whole sheet has: its pins' inside it,
/// its own and its title outside, none over another, in each of its four turns.
#[test]
fn the_names_of_a_chip_and_its_pins_are_clear_however_it_is_turned() {
    let dir = std::env::temp_dir().join(format!("simf-gui-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let long = "format = 1\n[component]\nname = \"long_names\"\ntitle = \"Long names\"\n\
                pins = [\"output_a\", \"output_b\", \"enable_b\", \"enable_a\"]\n\
                [[resistor]]\nname = \"r\"\nbetween = [\"output_a\", \"enable_a\"]\nvalue = \"1k\"\n";
    std::fs::write(dir.join("long_names.toml"), long).unwrap();
    let catalog = Catalog::new(vec![dir.clone()]);
    for name in [
        "74hc595",
        "74hc4511",
        "atmega328p",
        "timer555",
        "relay",
        "long_names",
        "dc_voltmeter",
        "arduino_uno",
        "esp32c3",
        "esp32c3_devkit",
        "oscilloscope",
        "signal_generator",
    ] {
        let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
        let kind = PartKind::Component(name.into());
        let parts: Vec<Part> = turns
            .iter()
            .enumerate()
            .map(|(k, &turn)| {
                let at = Point::new(k as i32 % 2 * 30, k as i32 / 2 * 30);
                Part::new(format!("U{k}"), kind.clone(), at).turned(turn, false)
            })
            .collect();
        let mut document = Document::default();
        document.change("parts", |s| {
            for part in &parts {
                s.add_part(part.clone());
            }
        });
        let mut h = Harness::builder()
            .with_size(Vec2::new(1700.0, 1300.0))
            .build_ui_state(
                |ui, app: &mut SimfApp| app.show(ui),
                SimfApp::new(document, vec![dir.clone()]),
            );
        h.run();
        h.key_press(Key::F);
        h.run();
        let screen = |p: [f32; 2]| {
            let from = h.state().screen_point(Point::new(0, 0)).unwrap();
            let to = h.state().screen_point(Point::new(1, 1)).unwrap();
            from + Vec2::new(p[0], p[1]) * (to.x - from.x)
        };
        let scale = screen([1.0, 0.0]).x - screen([0.0, 0.0]).x;
        // (Names are left out under 12, and no longer grow with the part from 25 on.)
        assert!((12.0..25.0).contains(&scale), "{name}: {scale}");

        let symbol = catalog.symbol(&kind).unwrap();
        let bodies: Vec<Rect> = parts
            .iter()
            .map(|part| {
                let corner = |p: Point| {
                    let p = [p.x as f32, p.y as f32];
                    screen(place_f(p, part.at, part.rotation, part.mirror))
                };
                Rect::from_two_pos(corner(symbol.body.0), corner(symbol.body.1))
            })
            .collect();
        let canvas = h.state().canvas_rect().unwrap();
        let mut texts: Vec<Vec<(String, Rect)>> = vec![Vec::new(); parts.len()];
        for shape in &h.output().shapes {
            let eframe::egui::Shape::Text(t) = &shape.shape else {
                continue;
            };
            let turn = eframe::emath::Rot2::from_angle(t.angle);
            let ink = t.galley.mesh_bounds.rotate_bb(turn);
            let ink = ink.translate(t.pos.to_vec2());
            if !canvas.contains(ink.center()) {
                continue;
            }
            let far = |k: &usize| bodies[*k].distance_to_pos(ink.center());
            let nearest = (0..bodies.len()).min_by(|a, b| far(a).total_cmp(&far(b)));
            // Nothing written is cut off by its display.
            let whole = shape.clip_rect.expand(0.5).contains_rect(ink);
            assert!(
                whole,
                "{name}: {} {ink:?} in {:?}",
                t.galley.text(),
                shape.clip_rect
            );
            texts[nearest.unwrap()].push((t.galley.text().to_owned(), ink));
        }
        for ((part, body), texts) in parts.iter().zip(&bodies).zip(&mut texts) {
            let turn = part.rotation;
            for (k, (one, a)) in texts.iter().enumerate() {
                for (two, b) in &texts[k + 1..] {
                    let over = a.intersect(*b);
                    let clear = over.width() <= 0.0 || over.height() <= 0.0;
                    assert!(clear, "{name} {turn:?}: {one} {a:?} over {two} {b:?}");
                }
            }
            // What is printed on the part itself is its drawing's (a pin may be called so too).
            texts.retain(|(text, ink)| {
                let printed = symbol
                    .shapes
                    .iter()
                    .any(|s| matches!(s, Shape::Text { text: t, .. } if t == text));
                let a_pin = symbol.pins.iter().any(|p| p.label == *text);
                !printed || a_pin || !body.contains(ink.center())
            });
            let title = catalog.caption(part);
            let mut wanted = vec![part.name.as_str()];
            wanted.extend(symbol.value.map(|_| title.as_str()));
            for caption in wanted {
                let Some((_, ink)) = texts.iter().find(|(t, _)| t == caption) else {
                    panic!("{name} {turn:?}: no {caption} in {texts:?}");
                };
                let over = ink.intersect(*body);
                assert!(
                    over.width() <= 0.0 || over.height() <= 0.0,
                    "{name} {turn:?}: {caption} {ink:?} over {body:?}"
                );
            }
            if symbol.pin_labels {
                for pin in &symbol.pins {
                    let found = texts
                        .iter()
                        .any(|(t, ink)| *t == pin.label && body.contains_rect(*ink));
                    assert!(found, "{name} {turn:?}: {} {texts:?}", pin.label);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_text_is_typed_where_it_is_placed_and_changes_no_net() {
    let mut h = harness(resistors(&[(0, 0)]));
    let before = netlist(&mut h);
    key(&mut h, Key::T);
    assert_eq!(h.state().tool(), &Tool::Text);
    click(&mut h, Point::new(0, 0));
    // The letters of the tools are typed, not obeyed.
    focused(&h).type_text("Sensor row");
    h.run();
    h.key_press(Key::W);
    h.run();
    assert_eq!(h.state().tool(), &Tool::Text);
    key(&mut h, Key::Enter);
    let texts = &h.state().document().schematic().texts;
    assert_eq!(texts.len(), 1);
    assert_eq!(
        (texts[0].text.as_str(), texts[0].at),
        ("Sensor row", Point::new(0, 0))
    );
    assert_eq!(netlist(&mut h), before);
    // It is selected: the pane edits it.
    let role = eframe::egui::accesskit::Role::MultilineTextInput;
    assert_eq!(h.get_by_role(role).value().as_deref(), Some("Sensor row"));
    h.get_by_role(role).focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_by_role(role).type_text("Input");
    h.run();
    click(&mut h, Point::new(6, 2));
    let said = |h: &Harness<'_, SimfApp>| h.state().document().schematic().texts[0].text.clone();
    assert_eq!(said(&h), "Input");
    // One undo takes back one change.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(said(&h), "Sensor row");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert!(h.state().document().schematic().texts.is_empty());
}

/// Whatever ends the typing but Escape keeps what was typed.
#[test]
fn a_new_text_is_kept_by_a_click_elsewhere() {
    type Click = fn(&mut Harness<'_, SimfApp>);
    let clicks: [(&str, Click); 4] = [
        ("the sheet", |h| click(h, Point::new(2, 6))),
        ("another tool", |h| h.get_by_label("Wire").click()),
        ("the right button", |h| right_click(h, Point::new(2, 6))),
        ("Play", |h| h.get_by_label("Play").click()),
    ];
    for (what, clicked) in clicks {
        let mut h = harness(resistors(&[(0, 0)]));
        key(&mut h, Key::T);
        click(&mut h, Point::new(6, 2));
        focused(&h).type_text("Sensors");
        h.run();
        clicked(&mut h);
        h.run_steps(4);
        let texts = &h.state().document().schematic().texts;
        assert_eq!(texts.len(), 1, "{what}");
        assert_eq!(texts[0].text, "Sensors", "{what}");
    }
}

#[test]
fn a_new_text_is_dropped_by_escape_and_when_it_is_empty() {
    let mut h = harness(resistors(&[(0, 0)]));
    key(&mut h, Key::T);
    click(&mut h, Point::new(6, 2));
    focused(&h).type_text("no");
    h.run();
    key(&mut h, Key::Escape);
    assert!(h.state().document().schematic().texts.is_empty());
    assert_eq!(h.state().tool(), &Tool::Text);
    click(&mut h, Point::new(6, 2));
    key(&mut h, Key::Enter);
    assert!(h.state().document().schematic().texts.is_empty());
}

#[test]
fn a_text_s_size_is_chosen_in_the_pane() {
    let mut document = resistors(&[(0, 0)]);
    let mut id = None;
    document.change("text", |s| {
        id = Some(s.add_text("Power", Point::new(6, 2), simf_schematic::TextSize::Normal));
    });
    document.select(id);
    let mut h = harness(document);
    h.get_by_label("size").click();
    h.run();
    h.get_by_label("Title").click();
    h.run();
    assert_eq!(
        h.state().document().schematic().texts[0].size,
        simf_schematic::TextSize::Title
    );
}
