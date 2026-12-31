//! The drawer below the sheet: what the last run said (Messages), the Serial monitor, the
//! chips' Wi-Fi (Network), SimF's phone (Phone), the waveforms (Graphs), the instruments'
//! panels and the netlist, one tab at a time,
//! with the status line beside the tabs.

use eframe::egui::{self, RichText};

use super::SimfApp;
use crate::said;
use crate::theme;

/// A tab of the drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Drawer {
    /// The problems and warnings.
    #[default]
    Messages,
    /// The Serial monitor: what the chips send, and lines to type into them.
    Serial,
    /// The Wi-Fi of the schematic's ESP32s, and their pages.
    Network,
    /// SimF's phone, for the chips' Bluetooth.
    Phone,
    /// The waveform viewer.
    Graphs,
    /// The libraries of the sketch in the Code tab, or the crates of the project.
    Libraries,
    /// The netlist the schematic gives (not for a netlist open as text: it is the
    /// centre then).
    Netlist,
    /// The instruments' front panels (the oscilloscopes').
    Instruments,
}

impl Drawer {
    /// The tab's name.
    pub fn name(self) -> &'static str {
        match self {
            Drawer::Messages => "Messages",
            Drawer::Serial => "Serial monitor",
            Drawer::Network => "Network",
            Drawer::Phone => "Phone",
            Drawer::Graphs => "Graphs",
            Drawer::Libraries => "Libraries",
            Drawer::Netlist => "Netlist",
            Drawer::Instruments => "Instruments",
        }
    }
}

/// The drawer's height when it first opens on Instruments: room for a front panel.
pub const INSTRUMENTS_HEIGHT: f32 = 440.0;

/// The drawer's height when it first opens on the Serial monitor: room for a dozen
/// lines in each pane.
pub const SERIAL_HEIGHT: f32 = 380.0;

/// The drawer's least height under the code when it first opens: the code keeps the rest.
pub const CODE_HEIGHT: f32 = 240.0;

/// The drawer's height when it first opens on the Libraries, under the code.
pub const LIBRARIES_HEIGHT: f32 = 350.0;

/// The part of a tall window's height the drawer has under the code when it first opens.
const CODE_SHARE: f32 = 0.32;

/// A row of buttons, for the serial lines of a chip of several, and what is around it.
const PORTS_ROW: f32 = 50.0;

impl SimfApp {
    /// The drawer's tab chosen. The next frame shows Messages instead if the window
    /// does not have it then (see [`SimfApp::show_drawer`]).
    pub fn drawer(&self) -> Drawer {
        self.drawer
    }

    /// Whether the drawer is open, or folded down to its row of tabs; `None` until the
    /// first frame decides.
    pub fn drawer_open(&self) -> Option<bool> {
        self.drawer_open
    }

    /// Opens the drawer on `tab`. A tab the window does not have when it is drawn
    /// (Graphs without waveforms, Netlist for a netlist open as text) shows Messages
    /// instead; the Serial monitor stays while it is chosen, empty without a pane.
    pub fn show_drawer(&mut self, tab: Drawer) {
        self.drawer = tab;
        self.drawer_open = Some(true);
    }

    /// The tabs the window has now, in order: Messages; the Serial monitor while the
    /// schematic has a part with a microcontroller (a netlist open as text: a port), or
    /// it is chosen; Network while it has an ESP32; Phone once a program of the live run has
    /// used Bluetooth; Graphs while there are waveforms; Libraries under a program;
    /// Instruments while the schematic has an oscilloscope or a signal generator; Netlist
    /// for a schematic.
    pub(super) fn drawer_tabs(&self) -> Vec<Drawer> {
        let mut tabs = vec![Drawer::Messages];
        if self.has_serial_tab() || self.drawer == Drawer::Serial {
            tabs.push(Drawer::Serial);
        }
        if self.has_network_tab() {
            tabs.push(Drawer::Network);
        }
        if self.phone().is_some() {
            tabs.push(Drawer::Phone);
        }
        if self.waves.is_some() {
            tabs.push(Drawer::Graphs);
        }
        if self.program_shown().is_some() {
            tabs.push(Drawer::Libraries);
        }
        if self.text.is_none() && (self.has_scope() || self.has_generator()) {
            tabs.push(Drawer::Instruments);
        }
        if self.text.is_none() {
            tabs.push(Drawer::Netlist);
        }
        tabs
    }

    /// How many messages there are: the run's problems, and the schematic's mistakes
    /// and warnings (its scopes' settings that cannot be read among them).
    fn message_count(&mut self) -> usize {
        let mut count = self.problems.len();
        if self.text.is_none() {
            count += self.scope_warnings().len() + self.monitor_warnings().len();
            count += self.network_problems().len();
            self.refresh_netlist();
            let netlist = self.netlist.as_ref().expect("refreshed");
            count += netlist.parameters.len();
            count += match &netlist.result {
                Ok(generated) => generated.warnings.len(),
                Err(problems) => problems.len(),
            };
        }
        count
    }

    /// The drawer below the sheet: open, or folded down to its row of tabs while it has
    /// nothing to show. It starts open if the schematic has messages.
    pub(super) fn drawer_panel(&mut self, ui: &mut egui::Ui) {
        if self.drawer_open.is_none() {
            let something = self.message_count() > 0 || self.waves.is_some();
            self.drawer_open = Some(something);
        }
        if self.drawer_open == Some(true) {
            // Instruments and the Serial monitor have their own heights, kept apart from
            // the other tabs'.
            let (id, size) = if self.code_shown() {
                // The code keeps most of the window, whichever tab is below it.
                let size = CODE_HEIGHT.max(ui.available_height() * CODE_SHARE);
                if self.drawer == Drawer::Libraries {
                    ("drawer code libraries", size.max(LIBRARIES_HEIGHT))
                } else if self.drawer == Drawer::Serial && self.text.is_none() {
                    let ports = self.serial_monitors().iter().any(|m| m.lines.len() > 1);
                    (
                        "drawer code serial",
                        size + if ports { PORTS_ROW } else { 0.0 },
                    )
                } else {
                    ("drawer code", size)
                }
            } else if self.drawer == Drawer::Instruments {
                ("drawer instruments", INSTRUMENTS_HEIGHT)
            } else if self.drawer == Drawer::Serial && self.text.is_none() {
                ("drawer serial", SERIAL_HEIGHT)
            } else if self.text.is_some() {
                ("drawer", 200.0)
            } else {
                ("drawer", 260.0)
            };
            let most = ui.available_height() - super::SHEET.y;
            let size = self.look.panel_size(id, size, most);
            let shown = egui::Panel::bottom(id)
                .resizable(true)
                .default_size(size)
                .show(ui, |ui| self.drawer_ui(ui));
            let height = shown.response.rect.height();
            self.look.panel_drawn(ui, id, height);
        } else {
            egui::Panel::bottom("drawer folded")
                .resizable(false)
                .show(ui, |ui| self.drawer_tabs_row(ui));
        }
    }

    /// The drawer's tabs and the status line. A click on a tab opens the drawer on it;
    /// on the tab shown, it folds the drawer.
    fn drawer_tabs_row(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        let tabs = self.drawer_tabs();
        if !tabs.contains(&self.drawer) {
            self.drawer = Drawer::Messages;
        }
        let open = self.drawer_open == Some(true);
        let count = self.message_count();
        ui.horizontal(|ui| {
            for tab in tabs {
                let shown = open && self.drawer == tab;
                let hint = if shown {
                    "Click to fold the drawer"
                } else {
                    "Click to show it"
                };
                let name = if tab == Drawer::Serial {
                    self.serial_tab_name()
                } else {
                    tab.name().to_string()
                };
                if ui
                    .selectable_label(shown, RichText::new(name).strong())
                    .on_hover_text(hint)
                    .clicked()
                {
                    if shown {
                        self.drawer_open = Some(false);
                    } else {
                        self.show_drawer(tab);
                    }
                }
                if tab == Drawer::Messages && count > 0 {
                    ui.label(RichText::new(count.to_string()).small().color(colors.warn));
                }
            }
            ui.separator();
            // The status first, then the tool's hint: each cut short to the room left
            // (the whole text in its tooltip), so the row never runs past the drawer.
            if self.code_shown() {
                // The sheet's own messages and hints are out of place; the cursor's line
                // and column at the right, the status in the room left.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(position) = self.code_position() {
                        ui.label(RichText::new(position).color(colors.weak));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if let Some(status) = &self.status {
                            status_ui(ui, status);
                        }
                    });
                });
                return;
            }
            if let Some(status) = self.editor.message.as_ref().or(self.status.as_ref()) {
                status_ui(ui, status);
                ui.separator();
            }
            if self.text.is_none() {
                let (short, full) = match self.live_scene() {
                    Some((controls, _)) => super::live_mode::live_hint(&controls),
                    None if self.live.is_some() => Default::default(),
                    None => {
                        let tool = &self.editor.tool;
                        (tool.short_hint().into(), tool.hint().into())
                    }
                };
                // In full where there is room, in short where there is not, and not at all
                // rather than in part.
                if let Some(shown) = fitting(ui, &[&full, &short]) {
                    let hint = egui::Label::new(RichText::new(shown).color(colors.weak));
                    ui.add(hint.extend()).on_hover_text(&full);
                }
            }
        });
    }

    /// The open drawer: its tabs, then the tab shown.
    fn drawer_ui(&mut self, ui: &mut egui::Ui) {
        self.drawer_tabs_row(ui);
        ui.separator();
        match self.drawer {
            Drawer::Messages => self.messages_ui(ui),
            Drawer::Serial => self.serial_ui(ui),
            Drawer::Network => self.network_ui(ui),
            Drawer::Phone => self.phone_ui(ui),
            Drawer::Graphs => {
                if let Some(viewer) = &mut self.waves {
                    // Beside a schematic, the sheet can plot too: a probe, or Alt+click.
                    viewer.set_hint(if self.text.is_none() && self.waves_from_run {
                        crate::waves::SHEET_HINT
                    } else {
                        crate::waves::LIST_HINT
                    });
                    viewer.show(ui);
                }
            }
            Drawer::Libraries => self.libraries_ui(ui),
            Drawer::Netlist => self.netlist_ui(ui),
            Drawer::Instruments => self.instruments_ui(ui),
        }
    }

    /// The problems of the last run, then the schematic's mistakes and warnings.
    fn messages_ui(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let any = self.messages_list(ui);
                if !any {
                    ui.label(RichText::new("No problems.").color(colors.weak));
                }
            });
    }

    /// The netlist the schematic gives: what Run reads.
    fn netlist_ui(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        self.refresh_netlist();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let netlist = self.netlist.as_ref().expect("refreshed");
                match &netlist.result {
                    Ok(generated) => {
                        // While live: what runs, with the boards' USB-serial lines.
                        let text = self.live.as_ref().map_or(&generated.text, |l| &l.text);
                        ui.label(RichText::new(text).monospace());
                    }
                    Err(_) => {
                        ui.label(
                            RichText::new(
                                "The schematic has mistakes, so it gives no netlist: see \
                                 Messages.",
                            )
                            .color(colors.weak),
                        );
                    }
                }
            });
    }
}

/// The first of `texts` that the room left in the row takes whole.
pub(super) fn fitting<'t>(ui: &egui::Ui, texts: &[&'t str]) -> Option<&'t str> {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    let width = |text: &str| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.into(), font.clone(), color);
        galley.size().x
    };
    let room = ui.available_width();
    texts.iter().copied().find(|text| width(text) <= room)
}

/// The status line: `text`, cut short to the room left.
fn status_ui(ui: &mut egui::Ui, text: &str) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let job = said::job(text, &font, ui.visuals().strong_text_color());
    ui.add(egui::Label::new(job).truncate());
}
