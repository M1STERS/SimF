//! The front-panel knob on its own, driven headless with `egui_kittest`: turned by a
//! drag, by the wheel (a notch, and a touchpad's small scrolls adding up), by the arrow
//! keys once it has the keyboard, and pushed by a click on its centre.

use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::knob::{DRAG_PER_DETENT, Knob, POINTS_PER_DETENT};

/// What the knob did, over all frames.
#[derive(Default)]
struct Seen {
    detents: i32,
    pushes: u32,
}

fn panel(push: bool) -> Harness<'static, Seen> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(300.0, 200.0))
        .build_ui_state(
            move |ui, seen: &mut Seen| {
                // Keys either side of it, where the arrows could take the keyboard.
                let _ = ui.button("before");
                ui.add_space(20.0);
                let mut knob = Knob::new("SCALE", "1 V/div");
                if push {
                    knob = knob.push("50 %");
                }
                let turned = knob.show(ui);
                seen.detents += turned.detents;
                seen.pushes += u32::from(turned.pushed);
                ui.label("elsewhere");
                let _ = ui.button("after");
            },
            Seen::default(),
        );
    h.run();
    h
}

fn centre(h: &Harness<'_, Seen>) -> Pos2 {
    h.get_by_label("SCALE").rect().center()
}

fn button(h: &Harness<'_, Seen>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
}

fn drag(h: &mut Harness<'_, Seen>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.step();
    button(h, from, true);
    h.step();
    for k in 1..=6 {
        h.hover_at(from + (to - from) * (k as f32 / 6.0));
        h.step();
    }
    button(h, to, false);
    h.step();
    h.step();
}

fn click(h: &mut Harness<'_, Seen>, at: Pos2) {
    h.hover_at(at);
    h.step();
    button(h, at, true);
    h.step();
    button(h, at, false);
    h.step();
    h.step();
}

fn wheel(h: &mut Harness<'_, Seen>, unit: MouseWheelUnit, dy: f32) {
    h.event(Event::MouseWheel {
        unit,
        delta: Vec2::new(0.0, dy),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

#[test]
fn a_drag_up_turns_it_clockwise_by_whole_detents_and_down_turns_it_back() {
    let mut h = panel(false);
    // Start off the centre, so the press is a drag and not a push.
    let from = centre(&h) + Vec2::new(12.0, 0.0);
    drag(&mut h, from, from - Vec2::new(0.0, 3.5 * DRAG_PER_DETENT));
    assert_eq!(h.state().detents, 3);
    drag(&mut h, from, from + Vec2::new(0.0, 5.2 * DRAG_PER_DETENT));
    assert_eq!(h.state().detents, 3 - 5);
    // Right turns it clockwise too.
    drag(
        &mut h,
        from,
        from + Vec2::new(2.0 * DRAG_PER_DETENT + 1.0, 0.0),
    );
    assert_eq!(h.state().detents, 3 - 5 + 2);
    // A drag never pushes it.
    assert_eq!(h.state().pushes, 0);
}

#[test]
fn a_wheel_notch_is_a_detent_and_a_touchpad_s_small_scrolls_add_up() {
    let mut h = panel(false);
    h.hover_at(centre(&h));
    h.step();
    wheel(&mut h, MouseWheelUnit::Line, 1.0);
    assert_eq!(h.state().detents, 1);
    wheel(&mut h, MouseWheelUnit::Line, -3.0);
    assert_eq!(h.state().detents, -2);
    // Ten scrolls of a tenth of a detent each: one detent, not ten.
    for _ in 0..10 {
        wheel(
            &mut h,
            MouseWheelUnit::Point,
            0.1 * POINTS_PER_DETENT + 1e-3,
        );
    }
    assert_eq!(h.state().detents, -1);
    // The wheel somewhere else turns nothing.
    let away = h.get_by_label("elsewhere").rect().center();
    h.hover_at(away);
    h.step();
    wheel(&mut h, MouseWheelUnit::Line, 4.0);
    assert_eq!(h.state().detents, -1);
}

#[test]
fn the_arrow_keys_turn_it_only_once_it_has_the_keyboard() {
    let mut h = panel(false);
    h.key_press(Key::ArrowUp);
    h.step();
    assert_eq!(h.state().detents, 0);
    // A click on its edge gives it the keyboard (and is no push).
    let edge = centre(&h) + Vec2::new(15.0, 0.0);
    click(&mut h, edge);
    assert_eq!(h.state().detents, 0);
    for key in [Key::ArrowUp, Key::ArrowUp, Key::ArrowRight] {
        h.key_press(key);
        h.step();
    }
    assert_eq!(h.state().detents, 3);
    for key in [Key::ArrowDown, Key::ArrowLeft] {
        h.key_press(key);
        h.step();
    }
    assert_eq!(h.state().detents, 1);
}

#[test]
fn a_click_on_its_centre_pushes_a_knob_that_has_a_push_and_its_edge_does_not() {
    let mut h = panel(true);
    let at = centre(&h);
    click(&mut h, at);
    assert_eq!(h.state().pushes, 1);
    let at = centre(&h) + Vec2::new(16.0, 0.0);
    click(&mut h, at);
    assert_eq!(h.state().pushes, 1);
    assert_eq!(h.state().detents, 0);
    // Without a push, its centre does nothing.
    let mut h = panel(false);
    let at = centre(&h);
    click(&mut h, at);
    assert_eq!(h.state().pushes, 0);
}
