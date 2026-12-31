//! The menu bar (File, Edit, Place, Simulate, View, Help) and Help's two pages: the keys,
//! and what SimF is.
//!
//! What cannot be done now is greyed out rather than gone, so that a menu's items keep
//! their places, and an item with a key shows it.

use eframe::egui::{self, Button, RichText, Role, Ui, WidgetInfo};
use simf_core::SolverKind;

use super::{AfterTyping, Leave, SimfApp};
use crate::dialog::Buttons;
use crate::editor::Tool;
use crate::examples::{EXAMPLES, Example, ON_START_PAGE};
use crate::theme;

/// How much larger Zoom in makes the sheet.
const ZOOM: f32 = 1.25;

/// How much Larger and Smaller change the interface's size.
const SIZE_STEP: f32 = 0.1;

/// The width of the column of keys in Help › Keyboard shortcuts.
const KEY_WIDTH: f32 = 205.0;

/// A page of the Help menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HelpPage {
    Keys,
    About,
}

/// Keys that work in one place of the window: its name, and each key with what it does.
#[derive(Debug, Clone, Copy)]
pub struct KeyGroup {
    pub place: &'static str,
    pub keys: &'static [(&'static str, &'static str)],
}

/// The keys Help › Keyboard shortcuts lists.
pub const KEYS: &[KeyGroup] = &[
    KeyGroup {
        place: "Anywhere",
        keys: &[
            ("Ctrl+N", "New circuit"),
            ("Ctrl+O", "Open a file"),
            ("Ctrl+,", "Appearance"),
            ("Ctrl++, Ctrl+-, Ctrl+0", "Interface size"),
            ("F1", "This list"),
            ("Enter, Esc", "In a dialog: its main button, Cancel"),
            ("Enter, Esc", "In a field: enter what is typed, drop it"),
        ],
    },
    KeyGroup {
        place: "With a file open",
        keys: &[("Ctrl+S", "Save"), ("Ctrl+Shift+S", "Save as")],
    },
    KeyGroup {
        place: "Running",
        keys: &[
            ("F5", "Play"),
            ("F6", "Pause and resume"),
            ("Esc", "Stop"),
            ("Shift+F5", "Run for a set time"),
        ],
    },
    KeyGroup {
        place: "The sheet: tools",
        keys: &[
            ("S", "Select"),
            ("W", "Wire"),
            ("L", "Label"),
            ("T", "Text"),
            ("G", "Ground"),
            ("J", "Junction"),
            ("P", "Probe"),
            ("Esc", "Put the tool down"),
        ],
    },
    KeyGroup {
        place: "A knob or a slider, once clicked",
        keys: &[
            ("Up, Right", "Turn it up"),
            ("Down, Left", "Turn it down"),
            ("Home, End", "A slider to its ends"),
        ],
    },
    KeyGroup {
        place: "A generator's panel, once clicked",
        keys: &[
            ("0 to 9, ., -", "Type a value"),
            ("Enter", "Set it"),
            ("Backspace", "Take back what was typed last"),
            ("Esc", "Drop what is typed"),
        ],
    },
    KeyGroup {
        place: "The sheet: editing",
        keys: &[
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Y, Ctrl+Shift+Z", "Redo"),
            ("Ctrl+X, Ctrl+C, Ctrl+V", "Cut, copy, paste"),
            ("Ctrl+A", "Select all"),
            ("Del, Backspace", "Delete"),
            ("R", "Rotate"),
            ("M", "Mirror"),
            ("Space", "Turn the wire's corner"),
            ("Space and drag", "Move the sheet"),
            ("F", "Fit the circuit in the window"),
        ],
    },
    KeyGroup {
        place: "The code",
        keys: &[
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Y, Ctrl+Shift+Z", "Redo"),
            ("Tab, Shift+Tab", "Indent, and back"),
            ("Page Down, Page Up", "A page down or up"),
            ("Ctrl+Space", "Names that may come next"),
            ("Up, Down", "In the names: choose one"),
            ("Enter, Tab", "In the names: take it"),
            ("Esc", "Close the names, or Find"),
            ("Ctrl+/", "Comment, or code again"),
            ("Ctrl+F", "Find"),
            ("F3, Shift+F3", "Next match, the one before"),
            ("Enter, Shift+Enter", "In Find: next match, the one before"),
            ("Ctrl+H", "Replace"),
            ("Enter", "In Replace with: replace"),
            ("Ctrl+G", "Go to a line"),
        ],
    },
    KeyGroup {
        place: "The graphs, with the pointer over them",
        keys: &[
            ("F", "Fit"),
            ("Backspace", "Back to the view before"),
            ("1, 2", "Put a cursor at the pointer"),
            ("Del", "Remove the selected trace"),
        ],
    },
];

/// `button`, called `name`, with its key at the right. Its key is told apart from its name
/// to a screen reader (egui would read "Undo Ctrl+Z" as the name).
fn keyed(ui: &mut Ui, enabled: bool, button: Button<'_>, name: &str, key: &str) -> egui::Response {
    if key.is_empty() {
        return ui.add_enabled(enabled, button);
    }
    let response = ui.add_enabled(enabled, button.shortcut_text(key));
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_keyboard_shortcut(key);
    });
    response
}

/// An item of a menu, with its key at the right (`""`: it has none). A click closes the menu.
fn item(ui: &mut Ui, enabled: bool, name: &str, key: &str) -> egui::Response {
    let response = keyed(ui, enabled, Button::new(name), name, key);
    if response.clicked() {
        ui.close();
    }
    response
}

impl SimfApp {
    pub(super) fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| self.file_menu(ui));
            // The start page has nothing to edit, run or view.
            if !self.start {
                ui.menu_button("Edit", |ui| self.edit_menu(ui));
                ui.menu_button("Place", |ui| self.place_menu(ui));
                ui.menu_button("Simulate", |ui| self.simulate_menu(ui));
                ui.menu_button("View", |ui| self.view_menu(ui));
            }
            ui.menu_button("Help", |ui| self.help_menu(ui));
        });
    }

    /// Whether the window's centre is the sheet, not code, text or waveforms.
    pub(super) fn sheet_shown(&self) -> bool {
        self.text.is_none() && !self.waves_only && !self.start && !self.code_shown()
    }

    /// The entry of the example `EXAMPLES[k]` in File › Examples.
    fn example_item(&mut self, ui: &mut Ui, k: usize, example: &Example) {
        if item(ui, true, example.name, "")
            .on_hover_text(example.description)
            .clicked()
        {
            self.ask_or(Leave::Example(k), &ui.ctx().clone());
        }
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if item(ui, true, "New", "Ctrl+N").clicked() {
            self.ask_or(Leave::New, &ctx);
        }
        if item(ui, true, "Open…", "Ctrl+O")
            .on_hover_text("A schematic (.simf), or a netlist (.cir, .net, .sp) as text")
            .clicked()
        {
            self.ask_or(Leave::Open, &ctx);
        }
        let recent = self.recent_files();
        ui.add_enabled_ui(!recent.is_empty(), |ui| {
            ui.menu_button("Open recent", |ui| {
                for path in recent {
                    let name = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    if item(ui, true, &name, "")
                        .on_hover_text(path.display().to_string())
                        .clicked()
                    {
                        self.ask_or(Leave::OpenPath(path), &ctx);
                    }
                }
            });
        });
        ui.menu_button("Examples", |ui| {
            let (first, more) = EXAMPLES.split_at(ON_START_PAGE);
            for (k, example) in first.iter().enumerate() {
                self.example_item(ui, k, example);
            }
            ui.separator();
            ui.menu_button("More", |ui| {
                for (k, example) in more.iter().enumerate() {
                    self.example_item(ui, ON_START_PAGE + k, example);
                }
            });
        });
        if item(ui, true, "Import KiCad schematic…", "")
            .on_hover_text("A .kicad_sch file of KiCad 8 or later, as a new circuit")
            .clicked()
        {
            self.ask_or(Leave::ImportKicad, &ctx);
        }
        let can_start = !self.start && !self.waves_only && self.live.is_none();
        if item(ui, can_start, "Start page", "")
            .on_hover_text("New circuit, Open…, the recent files and the examples")
            .clicked()
        {
            self.show_start_page();
        }
        ui.separator();
        // On the Code tab Ctrl+S saves the program shown.
        let code = self.code_shown();
        if code
            && let Some(name) = self.code_name()
            && item(ui, true, &format!("Save {name}"), "Ctrl+S").clicked()
        {
            self.save_code();
        }
        let (save, key, save_as) = if code {
            ("Save the circuit", "", "Save the circuit as…")
        } else {
            ("Save", "Ctrl+S", "Save as…")
        };
        if item(ui, !self.start, save, key).clicked() {
            self.save();
        }
        if item(ui, !self.start, save_as, "Ctrl+Shift+S").clicked() {
            self.save_as();
        }
        let circuit = self.text.is_none() && !self.start;
        if item(ui, circuit, "Export netlist…", "").clicked() {
            self.export_netlist();
        }
        let image = circuit && !self.waves_only && !self.document.schematic().is_empty();
        ui.add_enabled_ui(image, |ui| {
            ui.menu_button("Export image", |ui| {
                if item(ui, true, "On white…", "")
                    .on_hover_text("The whole circuit in light colours, for a document")
                    .clicked()
                {
                    self.export_image(&ctx, true);
                }
                if item(ui, true, "In this theme's colours…", "")
                    .on_hover_text("The whole circuit as the sheet shows it")
                    .clicked()
                {
                    self.export_image(&ctx, false);
                }
            });
        });
        let can_edit = circuit && self.live.is_none() && !self.waves_only;
        if item(ui, can_edit, "Circuit properties…", "")
            .on_hover_text("The circuit's title and directives")
            .clicked()
        {
            self.circuit_open = true;
        }
        ui.separator();
        if item(ui, true, "Open waveforms…", "").clicked() {
            self.open_waves_dialog();
        }
        let results = self.results.is_some() && !self.start;
        if item(ui, results, "Save results as…", "")
            .on_hover_text(
                "The last run's results: a .raw file for each analysis, or everything in one \
                 .simr file",
            )
            .on_disabled_hover_text(
                "No results to save: Run for… (Shift+F5) first. Play's points are not \
                 saved: the viewer thins them as they come",
            )
            .clicked()
        {
            self.save_results_dialog();
        }
        let waves = self.waves.is_some() && !self.waves_only;
        if item(ui, waves, "Close waveforms", "").clicked() {
            self.waves = None;
        }
        ui.separator();
        if item(ui, true, "Quit", "").clicked() {
            self.ask_or(Leave::Quit, &ctx);
        }
    }

    fn edit_menu(&mut self, ui: &mut Ui) {
        if self.code_shown() {
            self.code_menu(ui);
            return;
        }
        if !self.sheet_shown() {
            let why = if self.text.is_some() {
                "Edit the netlist with the keyboard: Ctrl+Z, Ctrl+C, Ctrl+V…"
            } else {
                "There is no circuit to edit in this window"
            };
            ui.label(RichText::new(why).weak());
            return;
        }
        if self.live.is_some() {
            ui.label(RichText::new("Stop Play (Esc) to edit").weak());
            return;
        }
        let ctx = ui.ctx().clone();
        let undo = self.document.undo_label().map(|l| format!("Undo {l}"));
        let name = undo.as_deref().unwrap_or("Undo");
        if item(ui, undo.is_some(), name, "Ctrl+Z").clicked() {
            self.document.undo();
        }
        let redo = self.document.redo_label().map(|l| format!("Redo {l}"));
        let name = redo.as_deref().unwrap_or("Redo");
        if item(ui, redo.is_some(), name, "Ctrl+Y").clicked() {
            self.document.redo();
        }
        ui.separator();
        let selected = !self.document.selection().is_empty();
        if item(ui, selected, "Cut", "Ctrl+X").clicked()
            && let Some(text) = self.editor.cut(&mut self.document)
        {
            ctx.copy_text(text);
        }
        if item(ui, selected, "Copy", "Ctrl+C").clicked()
            && let Some(text) = self.editor.copy(&self.document)
        {
            ctx.copy_text(text);
        }
        if item(ui, self.editor.can_paste(), "Paste", "Ctrl+V").clicked() {
            self.editor.paste(&mut self.document, None);
        }
        if item(ui, selected, "Delete", "Del").clicked() {
            self.editor.delete(&mut self.document);
        }
        if item(ui, true, "Select all", "Ctrl+A").clicked() {
            self.editor.select_all(&mut self.document);
        }
        ui.separator();
        if item(ui, true, "Rotate", "R").clicked() {
            self.editor.rotate(&mut self.document, &self.catalog);
        }
        if item(ui, true, "Mirror", "M").clicked() {
            self.editor.mirror(&mut self.document, &self.catalog);
        }
    }

    /// What goes on the sheet: the parts, and the tools for the rest.
    fn place_menu(&mut self, ui: &mut Ui) {
        let can = self.sheet_shown() && self.live.is_none();
        let why = if self.live.is_some() {
            "Stop Play (Esc) to edit"
        } else {
            "Only on a circuit's sheet"
        };
        if item(ui, can, "Part…", "")
            .on_hover_text("Search the parts list")
            .on_disabled_hover_text(why)
            .clicked()
        {
            self.look.place_mut().parts_list = true;
            self.parts.find = true;
        }
        ui.separator();
        for (tool, key) in [
            (Tool::Wire, "W"),
            (Tool::Label, "L"),
            (Tool::Text, "T"),
            (Tool::Ground, "G"),
            (Tool::Junction, "J"),
            (Tool::Probe, "P"),
        ] {
            if item(ui, can, tool.name(), key)
                .on_hover_text(tool.hint())
                .on_disabled_hover_text(why)
                .clicked()
            {
                self.editor.set_tool(tool);
            }
        }
        ui.separator();
        self.models_menu(ui);
        if item(ui, true, "Reload the component library", "")
            .on_hover_text("Reads the component files again, after a change to one")
            .clicked()
        {
            self.catalog.refresh();
            self.reload_library();
        }
    }

    fn simulate_menu(&mut self, ui: &mut Ui) {
        let can_run = !self.waves_only && self.running.is_none() && self.live.is_none();
        let schematic = self.text.is_none() && !self.waves_only;
        if item(ui, can_run, "Play", "F5")
            .on_hover_text(
                "Run the circuit in real time until Stop; its parts are worked by the pointer",
            )
            .clicked()
        {
            self.once_typed(ui.ctx(), AfterTyping::Play);
        }
        let paused = self
            .live_status()
            .is_some_and(|s| s.state == crate::run::State::Paused);
        let pause = if paused { "Resume" } else { "Pause" };
        if item(ui, self.live.is_some(), pause, "F6").clicked() {
            self.pause_or_resume();
        }
        let runs = self.running.is_some() || self.live.is_some();
        if item(ui, runs, "Stop", "Esc").clicked() {
            self.stop();
        }
        ui.separator();
        if self.text.is_some()
            && item(ui, can_run, "Run", "")
                .on_hover_text("Run the netlist's own commands, as simf run does")
                .clicked()
        {
            self.run();
        }
        if item(ui, schematic && can_run, "Run for…", "Shift+F5")
            .on_hover_text("A transient of a set length, run as fast as it can")
            .clicked()
        {
            self.open_run_for();
        }
        if item(ui, schematic && can_run, "Advanced analysis…", "")
            .on_hover_text(
                "The circuit's analysis: operating point, DC or AC sweep, transient, or a \
                 command of your own",
            )
            .clicked()
        {
            self.edit_command();
        }
        ui.separator();
        ui.menu_button("Linear solver", |ui| {
            for (kind, name) in [
                (SolverKind::Auto, "Automatic"),
                (SolverKind::Dense, "Dense"),
                (SolverKind::Sparse, "Sparse"),
            ] {
                ui.radio_value(&mut self.solver, kind, name);
            }
            ui.label(RichText::new("It changes the speed, not the results").weak());
        });
        ui.menu_button("Threads for .step", |ui| {
            ui.radio_value(&mut self.jobs, None, "One per core");
            ui.radio_value(&mut self.jobs, Some(1), "One");
            ui.label(RichText::new("The results are the same with any number").weak());
        });
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.text.is_none() && !self.waves_only {
            let code = self.code_shown();
            if ui.radio(!code, "Circuit").clicked() {
                self.show_code(false);
                ui.close();
            }
            if ui.radio(code, "Code").clicked() {
                if !code {
                    self.once_typed(&ctx, AfterTyping::Code);
                }
                ui.close();
            }
            ui.separator();
        }
        if !self.waves_only {
            ui.menu_button("Panels", |ui| self.panels_menu(ui));
        }
        let sheet = self.sheet_shown();
        if item(ui, sheet, "Fit the circuit", "F").clicked() {
            self.view.fit_pending = true;
        }
        for (name, factor) in [("Zoom in", ZOOM), ("Zoom out", 1.0 / ZOOM)] {
            if keyed(ui, sheet, Button::new(name), name, "Wheel").clicked() {
                self.view.zoom(factor);
            }
        }
        ui.add_enabled(
            sheet,
            egui::Checkbox::new(&mut self.show_values, "Operating point values"),
        )
        .on_hover_text("The voltages and currents of the last .op, written on the sheet");
        ui.separator();
        ui.menu_button("Interface size", |ui| {
            let size = self.look.settings().size;
            ui.label(RichText::new(format!("Now {:.0} %", 100.0 * size)).weak());
            for (name, key, new) in [
                ("Larger", "Ctrl++", size + SIZE_STEP),
                ("Smaller", "Ctrl+-", size - SIZE_STEP),
                ("100 %", "Ctrl+0", 1.0),
            ] {
                if keyed(ui, true, Button::new(name), name, key).clicked() {
                    self.look.set_size(new);
                }
            }
        });
        ui.menu_button("Theme", |ui| self.theme_menu(ui));
        let open = self.appearance_open();
        let button = Button::selectable(open, "Appearance…");
        if keyed(ui, true, button, "Appearance…", "Ctrl+,")
            .on_hover_text("Themes, your own colours, the interface's size, the grid")
            .clicked()
        {
            if open {
                self.show_appearance(false);
            } else {
                self.once_typed(&ctx, AfterTyping::Appearance);
            }
            ui.close();
        }
    }

    /// View › Panels: the two beside the sheet, then the tabs of the drawer below it.
    fn panels_menu(&mut self, ui: &mut Ui) {
        let beside = self.sheet_shown() && self.live.is_none();
        let appearance = self.appearance_open();
        const AWAY: &str = "Beside the circuit, while no run goes on";
        let place = self.look.place_mut();
        for (shown, name, can, why) in [
            (&mut place.parts_list, "Parts list", beside, AWAY),
            (
                &mut place.property_pane,
                "Property pane",
                beside && !appearance,
                if appearance {
                    "Appearance is in its place: close it first"
                } else {
                    AWAY
                },
            ),
        ] {
            ui.add_enabled(can, egui::Checkbox::new(shown, name))
                .on_disabled_hover_text(why);
        }
        ui.separator();
        ui.label(RichText::new("Below").weak());
        let open = self.drawer_open() == Some(true);
        for tab in self.drawer_tabs() {
            let shown = open && self.drawer() == tab;
            if ui.radio(shown, tab.name()).clicked() {
                self.show_drawer(tab);
                ui.close();
            }
        }
        if ui.radio(!open, "Nothing").clicked() {
            self.drawer_open = Some(false);
            ui.close();
        }
    }

    fn help_menu(&mut self, ui: &mut Ui) {
        if item(ui, true, "Keyboard shortcuts", "F1").clicked() {
            self.help = Some(HelpPage::Keys);
        }
        let can_start = !self.start && !self.waves_only && self.live.is_none();
        if item(ui, can_start, "Examples", "")
            .on_hover_text("Circuits to open and play, on the start page")
            .clicked()
        {
            self.show_start_page();
        }
        ui.separator();
        let idle = self.live.is_none() && self.running.is_none();
        if item(ui, idle, "Set up Arduino boards…", "")
            .on_hover_text(
                "Downloads what compiles sketches: arduino-cli, and the boards' platforms",
            )
            .clicked()
        {
            self.set_up_boards();
        }
        if item(ui, idle, "Set up Rust for the ESP32-C3…", "")
            .on_hover_text("Downloads what builds its Rust programs, as a copy of SimF's own")
            .clicked()
        {
            self.set_up_rust();
        }
        if item(ui, true, "Check for updates…", "")
            .on_hover_text("Whether there is a newer SimF, and what changed in it")
            .clicked()
        {
            self.check_for_updates();
        }
        if item(ui, true, "Report a bug…", "")
            .on_hover_text("Opens a new report on GitHub, in your browser")
            .clicked()
        {
            self.report_a_bug();
        }
        if item(ui, true, "About SimF", "").clicked() {
            self.help = Some(HelpPage::About);
        }
    }

    /// The page of the Help menu that is open.
    pub(super) fn help_page(&mut self, ctx: &egui::Context) {
        let Some(page) = self.help else {
            // The cursor goes back to the code, once the page no longer holds the keyboard.
            if std::mem::take(&mut self.help_closed) && self.code_shown() {
                self.focus_code();
            }
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("help")).show(ctx, |ui| {
            match page {
                HelpPage::Keys => keys_page(ui),
                HelpPage::About => about_page(ui),
            }
            close = Buttons::close().show(ui).is_some();
        });
        if close || modal.should_close() {
            self.help = None;
            self.help_closed = true;
            ctx.request_repaint();
        }
    }
}

fn keys_page(ui: &mut Ui) {
    let colors = theme::of(ui.ctx());
    let window = ui.ctx().content_rect().size();
    ui.set_width((window.x - 80.0).min(800.0));
    // Lines of text, not buttons.
    ui.spacing_mut().interact_size.y = 18.0;
    ui.heading("Keyboard shortcuts");
    ui.add_space(8.0);
    egui::ScrollArea::vertical()
        .max_height((window.y - 180.0).max(120.0))
        .show(ui, |ui| {
            ui.columns(2, |columns| {
                // The window's own, the tools and what is clicked; then editing, the code
                // and the graphs.
                let (left, right) = KEYS.split_at(6);
                for (ui, groups) in columns.iter_mut().zip([left, right]) {
                    for group in groups {
                        ui.label(RichText::new(group.place).font(theme::bold_font(15.0)));
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for (key, what) in group.keys {
                            ui.horizontal_top(|ui| {
                                let key = RichText::new(*key).monospace().color(colors.told);
                                let start = ui.cursor().left();
                                ui.label(key);
                                ui.add_space(start + KEY_WIDTH - ui.cursor().left());
                                // On a second line in a narrow window, not over the next
                                // column.
                                ui.add(egui::Label::new(*what).wrap());
                            });
                        }
                        ui.add_space(12.0);
                    }
                }
            });
        });
}

fn about_page(ui: &mut Ui) {
    let colors = theme::of(ui.ctx());
    ui.set_width(420.0);
    ui.heading("SimF");
    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
    ui.add_space(8.0);
    ui.label("An electronics simulator: draw a circuit, play it, and measure it.");
    ui.add_space(8.0);
    ui.label(
        "Free software under the GNU General Public License, version 3 or later: you may \
         use, study, share and change it. It comes with no warranty.",
    );
    ui.add_space(8.0);
    ui.label(
        RichText::new(
            "The text is set in Atkinson Hyperlegible Next and Mono, by the Braille Institute \
             of America, under the SIL Open Font License 1.1.",
        )
        .color(colors.weak),
    );
}
