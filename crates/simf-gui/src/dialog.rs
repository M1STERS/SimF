//! What every dialog ends with: its main button in the lower right corner, Cancel beside
//! it, and any third choice at the left. Enter is the main button and Esc (or a click
//! beside the dialog) is Cancel, which `egui::Modal` tells.

use eframe::egui::{self, Align, Button, Id, Key, Layout, Ui};

use crate::theme;

/// What was chosen in a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pressed {
    /// The main button, or Enter.
    Main,
    /// Cancel.
    Cancel,
    /// The third choice.
    Other,
}

/// The last row of a dialog.
pub(crate) struct Buttons<'a> {
    main: &'a str,
    hint: Option<&'a str>,
    can: bool,
    enter: bool,
    cancel: Option<&'a str>,
    other: Option<(&'a str, String)>,
}

impl<'a> Buttons<'a> {
    /// The button `main`, and Cancel.
    pub fn new(main: &'a str) -> Self {
        Self {
            main,
            hint: None,
            can: true,
            enter: true,
            cancel: Some("Cancel"),
            other: None,
        }
    }

    /// Close alone.
    pub fn close() -> Self {
        Self {
            cancel: None,
            ..Self::new("Close")
        }
    }

    /// Whether the main button can be pressed.
    pub fn can(self, can: bool) -> Self {
        Self { can, ..self }
    }

    /// The main button's tooltip.
    pub fn hint(self, hint: &'a str) -> Self {
        Self {
            hint: Some(hint),
            ..self
        }
    }

    /// Cancel by another name.
    pub fn cancel(self, name: &'a str) -> Self {
        Self {
            cancel: Some(name),
            ..self
        }
    }

    /// No Cancel: the main button is the way out.
    pub fn no_cancel(self) -> Self {
        Self {
            cancel: None,
            ..self
        }
    }

    /// A third choice, with its tooltip (none if empty).
    pub fn other(self, name: &'a str, hint: String) -> Self {
        Self {
            other: Some((name, hint)),
            ..self
        }
    }

    /// Enter does nothing: for a question that something else than the user opens, maybe
    /// while they type.
    pub fn without_enter(self) -> Self {
        Self {
            enter: false,
            ..self
        }
    }

    /// Draws the row, after everything else of the dialog: what was chosen, if anything.
    pub fn show(self, ui: &mut Ui) -> Option<Pressed> {
        let colors = theme::of(ui.ctx());
        let mut choice = None;
        ui.add_space(8.0);
        let row = egui::Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            let main = ui.add_enabled(self.can, theme::main_button(&colors, self.main));
            let main = match self.hint {
                Some(hint) => main.on_hover_text(hint),
                None => main,
            };
            if main.clicked() {
                choice = Some(Pressed::Main);
            }
            if let Some(cancel) = self.cancel
                && ui.button(cancel).clicked()
            {
                choice = Some(Pressed::Cancel);
            }
            if let Some((name, hint)) = &self.other {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let mut other = ui.add(Button::new(*name));
                    if !hint.is_empty() {
                        other = other.on_hover_text(hint);
                    }
                    if other.clicked() {
                        choice = Some(Pressed::Other);
                    }
                });
            }
        });
        // (Asked in every frame: it keeps when the dialog opened.)
        let enter = enter(ui);
        if choice.is_none() && self.enter && self.can && enter {
            choice = Some(Pressed::Main);
        }
        choice
    }
}

/// Whether Enter was pressed for the dialog `ui` is in: not for one below another, or with
/// a list open over it; not on a button or in a field of several lines, which have their
/// own use for it (a field of one line gives the keyboard up at Enter); and neither the
/// Enter that opened the dialog nor its repeats while it is held.
fn enter(ui: &Ui) -> bool {
    let ctx = ui.ctx();
    let id = Id::unique(("dialog", ui.layer_id()));
    let now = ctx.cumulative_frame_nr();
    // The frame it opened in, and the last it was drawn in.
    let opened = ctx.data_mut(|d| {
        let (opened, last) = d.get_temp::<(u64, u64)>(id).unwrap_or((now, now));
        let opened = if now > last + 1 { now } else { opened };
        d.insert_temp(id, (opened, now));
        opened
    });
    opened < now
        && ctx.input(|i| i.events.iter().any(first_enter))
        && ctx.memory(|m| m.focused().is_none() && m.top_modal_layer() == Some(ui.layer_id()))
        && !egui::Popup::is_any_open(ctx)
}

/// Enter going down, not held.
fn first_enter(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: Key::Enter,
            pressed: true,
            repeat: false,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use eframe::egui::{TextEdit, Vec2};
    use egui_kittest::Harness;

    use super::*;
    use egui_kittest::kittest::Queryable;

    /// A field whose Enter opens a dialog, and what was chosen in it so far.
    #[derive(Default)]
    struct State {
        text: String,
        open: bool,
        cannot: bool,
        chosen: Vec<Pressed>,
    }

    fn window(ui: &mut Ui, state: &mut State) {
        let name = ui.label("Name").id;
        let field = ui
            .add(TextEdit::singleline(&mut state.text))
            .labelled_by(name);
        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            state.open = true;
        }
        if state.open {
            egui::Modal::new(Id::unique("asked")).show(ui.ctx(), |ui| {
                ui.set_width(200.0);
                if let Some(choice) = Buttons::new("Go").can(!state.cannot).show(ui) {
                    state.chosen.push(choice);
                    state.open = false;
                }
            });
        }
    }

    #[test]
    fn enter_presses_the_main_button_but_not_with_the_enter_that_opened_the_dialog() {
        let mut h = Harness::builder()
            .with_size(Vec2::new(400.0, 300.0))
            .build_ui_state(window, State::default());
        crate::apply_theme(&h.ctx);
        h.run();
        // Twice: what is known of the first time says nothing of the second.
        for times in 1..=2 {
            h.state_mut().text.clear();
            h.get_by_role(egui::accesskit::Role::TextInput).focus();
            h.run();
            h.key_press(Key::Enter);
            h.run();
            assert!(h.state().open, "open, and not answered");
            // Not while the main button cannot be pressed.
            h.state_mut().cannot = true;
            h.key_press(Key::Enter);
            h.run();
            assert!(h.state().open);
            h.state_mut().cannot = false;
            h.key_press(Key::Enter);
            h.run();
            assert_eq!(h.state().chosen, vec![Pressed::Main; times]);
        }
    }
    /// Two dialogs open at once, as when the window is closed with one open.
    #[test]
    fn enter_answers_the_dialog_on_top_only() {
        let both = |ui: &mut Ui, (ready, chosen): &mut (bool, Vec<&str>)| {
            if !*ready {
                return;
            }
            for name in ["below", "above"] {
                egui::Modal::new(Id::unique(name)).show(ui.ctx(), |ui| {
                    ui.set_width(200.0);
                    if Buttons::new(name).show(ui).is_some() {
                        chosen.push(name);
                    }
                });
            }
        };
        let mut h = Harness::builder()
            .with_size(Vec2::new(400.0, 300.0))
            .build_ui_state(both, (false, Vec::new()));
        crate::apply_theme(&h.ctx);
        h.state_mut().0 = true;
        h.run();
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(h.state().1, ["above"]);
    }

    /// Held down, a key comes again and again: only the first counts.
    #[test]
    fn a_held_enter_answers_nothing() {
        let mut h = Harness::builder()
            .with_size(Vec2::new(400.0, 300.0))
            .build_ui_state(window, State::default());
        crate::apply_theme(&h.ctx);
        h.run();
        h.get_by_role(egui::accesskit::Role::TextInput).focus();
        h.run();
        // (egui tells the repeats itself: a key that goes down and is down already.)
        let enter = |pressed| egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for _ in 0..5 {
            h.event(enter(true));
            h.run();
            assert!(h.state().open && h.state().chosen.is_empty());
        }
        h.event(enter(false));
        h.event(enter(true));
        h.run();
        assert_eq!(h.state().chosen, [Pressed::Main]);
    }

    /// A list open over the dialog has the Enter.
    #[test]
    fn enter_with_a_list_open_is_not_the_dialog_s() {
        let list = |ui: &mut Ui, (ready, chosen): &mut (bool, Vec<Pressed>)| {
            if !*ready {
                return;
            }
            egui::Modal::new(Id::unique("asked")).show(ui.ctx(), |ui| {
                ui.set_width(200.0);
                egui::ComboBox::new("list", "List")
                    .selected_text("one")
                    .show_ui(ui, |ui| ui.label("two"));
                chosen.extend(Buttons::new("Go").show(ui));
            });
        };
        let mut h = Harness::builder()
            .with_size(Vec2::new(400.0, 300.0))
            .build_ui_state(list, (false, Vec::new()));
        crate::apply_theme(&h.ctx);
        h.state_mut().0 = true;
        h.run();
        h.get_by_role(egui::accesskit::Role::ComboBox).click();
        h.run();
        h.get_by_label("two");
        h.key_press(Key::Enter);
        h.run();
        assert!(h.state().1.is_empty());
    }
}
