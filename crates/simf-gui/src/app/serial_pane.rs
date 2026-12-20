//! The Serial monitor, a tab of the bottom drawer: a pane for each part of the schematic
//! that holds a microcontroller, side by side, with what its chip sends over USART0 and
//! a line to type into its serial line; or one log of them all, in time order. A
//! netlist open as text has no parts: it keeps a port picker (its chips, and its
//! `uart()` sources to type into).

use std::collections::HashMap;

use eframe::egui::{self, RichText, Vec2};
use simf_schematic::ItemId;

use super::SimfApp;
use crate::run::{
    BAUDS, Ending, Line, Listening, MonitorSettings, Terminal, UsbLine, UsbLines, View, lamp,
    line_bytes, stamp,
};
use crate::theme;

/// What the monitor's text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Ran {
    /// No run yet.
    #[default]
    Nothing,
    /// A live run (going on, or stopped since).
    Live,
    /// A run in time from Run for…, whose events were read at its end.
    Batch,
    /// A run not in time (`.op`, `.dc`, `.ac`): nothing to show.
    NotInTime,
}

/// A pane's state that is not saved: the line being typed, and whether it is in a
/// window of its own.
#[derive(Debug, Clone, Default)]
struct PaneUi {
    line: String,
    popped: bool,
}

/// The monitor and its state. What was received stays after a run ends, until the next
/// one starts.
#[derive(Debug, Default)]
pub(super) struct SerialPane {
    pub(super) terminal: Terminal,
    /// The serial lines of the last live run.
    pub(super) usb: Vec<UsbLine>,
    /// The parts of the last live run whose RX was wired to something else.
    listening: Vec<Listening>,
    /// The `uart()` sources of the last live run (the serial lines' too).
    pub(super) sources: Vec<String>,
    /// What the text comes from.
    ran: Ran,
    /// Each pane's state that is not saved, by part.
    panes: HashMap<ItemId, PaneUi>,
    /// Whether one log of all the shown panes is shown in their place (for the
    /// session: a setting of the window, not of a part).
    merged: bool,
    /// A netlist open as text: the port chosen (a [`SerialPort`]'s label), the line
    /// being typed, and its ending.
    port: Option<String>,
    line: String,
    ending: Ending,
}

/// Where a netlist open as text reads and types: a chip (its output, and its serial
/// line if it has one), or a `uart()` source that only types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialPort {
    /// Its name in the picker: the part's, or the source's.
    pub label: String,
    /// The part whose chip's output it shows.
    pub part: Option<String>,
    /// The source it types into.
    pub source: Option<String>,
}

/// A pane of the monitor: a part that holds a microcontroller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// The part's identity.
    pub id: ItemId,
    /// The part's name (`XU1`).
    pub part: String,
    /// Its component's title (`Arduino Uno`).
    pub title: String,
    /// Its settings.
    pub settings: MonitorSettings,
}

/// What a pane says after a run that is not in time.
pub const NOT_IN_TIME: &str =
    "The Serial monitor shows a run in time: Play, or Simulate › Run for…";

/// The least width of a pane: more panes than fit scroll sideways.
const PANE_WIDTH: f32 = 360.0;

/// The size of a pane's own window when it is popped out.
const WINDOW: Vec2 = Vec2::new(560.0, 380.0);

impl SerialPane {
    /// Forgets the document that is going away: what its runs received, its lines and
    /// its panes' state (ids start again in each document). Whether the combined log
    /// is shown stays, a setting of the window.
    pub(super) fn forget(&mut self) {
        *self = SerialPane {
            merged: self.merged,
            ..SerialPane::default()
        };
    }

    /// Starts over for a new live run. `names` are the parts' netlist and shown names
    /// ([`crate::run::sheet::renamed_parts`]; none for a netlist open as text).
    pub(super) fn begin(&mut self, lines: UsbLines, names: Vec<(String, String)>) {
        self.terminal.clear();
        self.terminal.name_parts(names);
        self.usb = lines.lines;
        self.listening = lines.listening;
        self.sources.clear();
        self.ran = Ran::Live;
    }

    /// Reads what the chips sent in a finished run from Run for… or Run: a run in time
    /// shows its first dataset's text; any other shows none.
    pub(super) fn after_batch(
        &mut self,
        simulation: &simf_netlist::Simulation,
        names: Vec<(String, String)>,
    ) {
        self.terminal.clear();
        self.terminal.name_parts(names);
        self.usb.clear();
        self.listening.clear();
        self.sources.clear();
        let dataset = simulation.runs.first().and_then(|r| r.datasets.first());
        match dataset {
            Some(d) if d.analysis == simf_core::AnalysisKind::Transient => {
                self.terminal.feed(&d.events);
                self.ran = Ran::Batch;
            }
            _ => self.ran = Ran::NotInTime,
        }
    }

    /// The ports of a netlist open as text: each chip with a serial line, then each
    /// other chip that sent, then each other `uart()` source.
    pub(super) fn ports(&self) -> Vec<SerialPort> {
        let mut ports: Vec<SerialPort> = self
            .usb
            .iter()
            .map(|u| SerialPort {
                label: u.part.clone(),
                part: Some(u.part.clone()),
                source: Some(u.source.clone()),
            })
            .collect();
        for part in self.terminal.parts() {
            if !ports.iter().any(|p| p.label.eq_ignore_ascii_case(part)) {
                ports.push(SerialPort {
                    label: part.to_string(),
                    part: Some(part.to_string()),
                    source: None,
                });
            }
        }
        for source in &self.sources {
            let usb = self
                .usb
                .iter()
                .any(|u| u.source.eq_ignore_ascii_case(source));
            if !usb && !ports.iter().any(|p| p.label.eq_ignore_ascii_case(source)) {
                ports.push(SerialPort {
                    label: source.clone(),
                    part: None,
                    source: Some(source.clone()),
                });
            }
        }
        ports
    }

    /// The port chosen, or the first.
    fn port(&self) -> Option<SerialPort> {
        let ports = self.ports();
        self.port
            .as_ref()
            .and_then(|l| ports.iter().find(|p| &p.label == l).cloned())
            .or_else(|| ports.into_iter().next())
    }

    /// Part `part`'s lines as its pane shows them, one string each: in its view, what
    /// was typed (with Echo) after `> `.
    fn rows(&self, part: &str, settings: &MonitorSettings) -> Vec<(String, bool)> {
        self.terminal
            .lines(part, settings.echo)
            .iter()
            .flat_map(|l| rows_of(l, settings.view).into_iter().map(|r| (r, l.typed)))
            .collect()
    }
}

/// A line as a pane shows it, on rows (see [`View::rows`]): what was typed after `> `,
/// its next rows under it.
fn rows_of(line: &Line<'_>, view: View) -> Vec<String> {
    let rows = view.rows(line.bytes);
    if !line.typed {
        return rows;
    }
    rows.into_iter()
        .enumerate()
        .map(|(k, r)| {
            if k == 0 {
                format!("> {r}")
            } else {
                format!("  {r}")
            }
        })
        .collect()
}

impl SimfApp {
    /// The monitor's panes: the schematic's parts that hold a microcontroller, in
    /// schematic order. None for a netlist open as text.
    pub fn serial_monitors(&self) -> Vec<Monitor> {
        if self.text.is_some() {
            return Vec::new();
        }
        self.document
            .schematic()
            .parts
            .iter()
            .filter_map(|part| {
                let simf_schematic::PartKind::Component(name) = &part.kind else {
                    return None;
                };
                let def = self.catalog.component(name).ok()?;
                def.has_mcu().then(|| Monitor {
                    id: part.id,
                    part: part.name.clone(),
                    title: def.title.clone(),
                    settings: MonitorSettings::from_map(&part.settings).0,
                })
            })
            .collect()
    }

    /// The monitor's pane of part `part` (its name, in any case).
    fn serial_monitor(&self, part: &str) -> Option<Monitor> {
        self.serial_monitors()
            .into_iter()
            .find(|m| m.part.eq_ignore_ascii_case(part))
    }

    /// The micro parts' monitor settings that cannot be read, for Messages.
    pub fn monitor_warnings(&self) -> Vec<String> {
        self.monitor_problems()
            .into_iter()
            .map(|(_, w)| w)
            .collect()
    }

    /// [`SimfApp::monitor_warnings`], each with its part.
    pub(super) fn monitor_problems(&self) -> Vec<(ItemId, String)> {
        self.serial_monitors()
            .iter()
            .filter_map(|m| {
                let part = self.document.schematic().part(m.id)?;
                let (_, problems) = MonitorSettings::from_map(&part.settings);
                Some(
                    problems
                        .into_iter()
                        .map(|p| (m.id, format!("{}: {p}", m.part)))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .collect()
    }

    /// Sets part `part`'s monitor settings: saved with the schematic, no step of undo,
    /// as a scope's knobs are. Whether there is such a pane.
    pub fn set_serial_settings(&mut self, part: &str, settings: MonitorSettings) -> bool {
        let Some(monitor) = self.serial_monitor(part) else {
            return false;
        };
        let Some(map) = self
            .document
            .schematic()
            .part(monitor.id)
            .map(|p| settings.written(&p.settings))
        else {
            return false;
        };
        self.document.set_settings(monitor.id, map);
        true
    }

    /// Sets the baud of part `part`'s serial line, from the next live run on.
    pub fn set_serial_baud(&mut self, part: &str, baud: u32) -> bool {
        let Some(monitor) = self.serial_monitor(part) else {
            return false;
        };
        self.set_serial_settings(
            part,
            MonitorSettings {
                baud,
                ..monitor.settings
            },
        )
    }

    /// What part `part`'s chip sent over USART0 in the last run, as the monitor's text
    /// shows it (no echo).
    pub fn serial_output(&self, part: &str) -> String {
        self.serial.terminal.text(part)
    }

    /// Part `part`'s pane as it reads: a row a line, in its view, with Echo's lines
    /// after `> `.
    pub fn serial_screen(&self, part: &str) -> String {
        let settings = self
            .serial_monitor(part)
            .map(|m| m.settings)
            .unwrap_or_default();
        let rows: Vec<String> = self
            .serial
            .rows(part, &settings)
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        rows.join("\n")
    }

    /// The combined log as it reads: the shown panes' lines in time order, each after
    /// its time and part, in columns (`    12.304 ms  XU1  › boot ok`).
    pub fn serial_log(&self) -> String {
        self.log_rows()
            .into_iter()
            .map(|(r, _)| r)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The combined log's rows, each with whether it was typed.
    fn log_rows(&self) -> Vec<(String, bool)> {
        let monitors: Vec<Monitor> = self
            .serial_monitors()
            .into_iter()
            .filter(|m| m.settings.shown)
            .collect();
        let parts: Vec<(&str, bool)> = monitors
            .iter()
            .map(|m| (m.part.as_str(), m.settings.echo))
            .collect();
        let width = monitors
            .iter()
            .map(|m| m.part.chars().count())
            .max()
            .unwrap_or(0);
        let merged = self.serial.terminal.merged(&parts);
        // The times right-aligned to the longest (a run of minutes has more digits).
        let stamps: Vec<String> = merged.iter().map(|(_, l)| stamp(l.time)).collect();
        let time_width = stamps.iter().map(String::len).max().unwrap_or(0);
        merged
            .into_iter()
            .zip(stamps)
            .flat_map(|((part, line), stamp)| {
                let view = monitors
                    .iter()
                    .find(|m| m.part.eq_ignore_ascii_case(part))
                    .map_or(View::Text, |m| m.settings.view);
                // A line's next rows under its first, with no time or part.
                rows_of(&line, view)
                    .into_iter()
                    .enumerate()
                    .map(|(k, r)| {
                        let row = if k == 0 {
                            format!("{stamp:>time_width$}  {part:<width$} › {r}")
                        } else {
                            format!("{:time_width$}  {:width$}   {r}", "", "")
                        };
                        (row, line.typed)
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Whether the combined log is shown in place of the panes.
    pub fn serial_merged(&self) -> bool {
        self.serial.merged
    }

    /// Shows the combined log in place of the panes, or the panes.
    pub fn set_serial_merged(&mut self, merged: bool) {
        self.serial.merged = merged;
    }

    /// Whether part `part`'s pane is in a window of its own.
    pub fn serial_popped(&self, part: &str) -> bool {
        self.serial_monitor(part)
            .is_some_and(|m| self.serial.panes.get(&m.id).is_some_and(|p| p.popped))
    }

    /// Puts part `part`'s pane in a window of its own, or back in the drawer.
    pub fn set_serial_popped(&mut self, part: &str, popped: bool) {
        if let Some(m) = self.serial_monitor(part) {
            self.serial.panes.entry(m.id).or_default().popped = popped;
        }
    }

    /// Whether part `part`'s RX and TX lamps are lit: while a live run goes on, for
    /// [`LAMP_SECONDS`](crate::run::LAMP_SECONDS) of its time after the chip received
    /// or sent a byte.
    pub fn serial_lamps(&self, part: &str) -> (bool, bool) {
        let now = self.live_status().map(|s| s.time);
        let lit = |last: Option<f64>| now.is_some_and(|t| lamp(last, t));
        (
            lit(self.serial.terminal.last_received(part)),
            lit(self.serial.terminal.last_sent(part)),
        )
    }

    /// Forgets what part `part`'s pane shows (its Clear key).
    pub fn clear_serial(&mut self, part: &str) {
        self.serial.terminal.clear_part(part);
    }

    /// Whether part `part` can be typed into now: the source its line types into, or
    /// why it cannot (`Press Play to type`; `RX (pd0) is wired to …`).
    pub fn serial_typing(&self, part: &str) -> Result<String, String> {
        if self.live.is_none() {
            return Err("Press Play to type".into());
        }
        if let Some(l) = self
            .serial
            .listening
            .iter()
            .find(|l| l.part.eq_ignore_ascii_case(part))
        {
            return Err(l.reason());
        }
        self.serial
            .usb
            .iter()
            .find(|u| u.part.eq_ignore_ascii_case(part))
            .map(|u| u.source.clone())
            .ok_or_else(|| format!("{part} has no serial line to type into"))
    }

    /// The ports of a netlist open as text, as its picker lists them.
    pub fn serial_ports(&self) -> Vec<SerialPort> {
        self.serial.ports()
    }

    /// Types `text` and the line ending into `port` of the live run, as Send does: for
    /// a schematic, a part's serial line (its ending, and kept for its Echo); for a
    /// netlist open as text, a port of the picker (its ending).
    pub fn send_serial(&mut self, port: &str, text: &str) -> Result<(), String> {
        let live = self
            .live
            .as_ref()
            .ok_or("no live run: start one to type into it")?;
        if self.text.is_some() {
            let ports = self.serial.ports();
            let port = ports
                .iter()
                .find(|p| p.label.eq_ignore_ascii_case(port))
                .ok_or_else(|| format!("`{port}` is not a port of this run"))?;
            let source = port
                .source
                .as_ref()
                .ok_or_else(|| format!("`{}` only sends: nothing types into it", port.label))?;
            return live
                .job
                .type_bytes(source, &line_bytes(text, self.serial.ending));
        }
        let monitor = self
            .serial_monitor(port)
            .ok_or_else(|| format!("`{port}` has no Serial monitor"))?;
        let source = self.serial_typing(&monitor.part)?;
        let bytes = line_bytes(text, monitor.settings.ending);
        live.job.type_bytes(&source, &bytes)?;
        let now = live.job.status().time;
        self.serial.terminal.typed(&monitor.part, now, &bytes);
        Ok(())
    }

    /// Sets the line ending typed after each line into a netlist open as text.
    pub fn set_serial_ending(&mut self, ending: Ending) {
        self.serial.ending = ending;
    }

    /// The Serial monitor tab's name: with the number of panes for a schematic.
    pub(super) fn serial_tab_name(&self) -> String {
        if self.text.is_some() {
            "Serial monitor".into()
        } else {
            format!("Serial monitor ({})", self.serial_monitors().len())
        }
    }

    /// Whether the drawer has the Serial monitor tab: a schematic with a micro part, or
    /// a netlist open as text with a port.
    pub(super) fn has_serial_tab(&self) -> bool {
        if self.text.is_some() {
            !self.serial.ports().is_empty()
        } else {
            !self.serial_monitors().is_empty()
        }
    }

    /// The Serial monitor tab.
    pub(super) fn serial_ui(&mut self, ui: &mut egui::Ui) {
        if self.text.is_some() {
            self.picker_ui(ui);
            return;
        }
        let monitors = self.serial_monitors();
        if monitors.is_empty() {
            ui.label(
                RichText::new(
                    "No microcontroller on the schematic: place an Arduino Uno or an \
                     ATmega328P, and press Play to see what it sends.",
                )
                .color(theme::WEAK),
            );
            return;
        }
        egui::Panel::bottom("serial show").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Show:");
                for m in &monitors {
                    let mut shown = m.settings.shown;
                    if ui
                        .checkbox(&mut shown, &m.part)
                        .on_hover_text(format!("{}'s pane ({})", m.part, m.title))
                        .changed()
                    {
                        self.set_serial_settings(
                            &m.part,
                            MonitorSettings {
                                shown,
                                ..m.settings
                            },
                        );
                    }
                }
                ui.separator();
                ui.checkbox(&mut self.serial.merged, "One log for all, with times")
                    .on_hover_text(
                        "The shown panes' lines in one log, in time order; type in a pane",
                    );
            });
        });
        let shown: Vec<Monitor> = monitors.into_iter().filter(|m| m.settings.shown).collect();
        if shown.is_empty() {
            ui.label(RichText::new("No pane shown: tick one below.").color(theme::WEAK));
            return;
        }
        if self.serial.merged {
            self.log_ui(ui);
            return;
        }
        let gap = ui.spacing().item_spacing.x;
        let n = shown.len() as f32;
        let width = ((ui.available_width() - gap * (n - 1.0)) / n).max(PANE_WIDTH);
        let height = ui.available_height();
        egui::ScrollArea::horizontal()
            .id_salt("serial panes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    for m in &shown {
                        ui.allocate_ui_with_layout(
                            Vec2::new(width, height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(Vec2::new(width, height));
                                if self.serial.panes.get(&m.id).is_some_and(|p| p.popped) {
                                    self.docked_note(ui, m);
                                } else {
                                    self.pane_ui(ui, m, false);
                                }
                            },
                        );
                    }
                });
            });
    }

    /// In the drawer, in the place of a pane in its own window.
    fn docked_note(&mut self, ui: &mut egui::Ui, m: &Monitor) {
        pane_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.label(
                RichText::new(format!("{}'s monitor is in its own window.", m.part))
                    .color(theme::WEAK),
            );
            if ui.button("Dock").clicked() {
                self.serial.panes.entry(m.id).or_default().popped = false;
            }
        });
    }

    /// One pane: its header, its screen and its line; in its own window (`popped`) or
    /// in the drawer.
    fn pane_ui(&mut self, ui: &mut egui::Ui, m: &Monitor, popped: bool) {
        let mut set = m.settings;
        let (rx, tx) = self.serial_lamps(&m.part);
        // The baud of the line the live run has, when it is not the one set.
        let running_baud = self
            .live
            .as_ref()
            .and_then(|_| {
                self.serial
                    .usb
                    .iter()
                    .find(|u| u.part.eq_ignore_ascii_case(&m.part))
            })
            .map(|u| u.baud)
            .filter(|&b| b != m.settings.baud);
        let mut clear = false;
        let mut pop = None;
        pane_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            // The part, its line's baud and the lamps; then how it shows, and the keys.
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(format!("{} · {}", m.part, m.title)).strong())
                        .truncate(),
                );
                let label = ui.label(RichText::new("Baud").small().color(theme::WEAK));
                egui::ComboBox::from_id_salt(("serial baud", m.id, popped))
                    .width(80.0)
                    .selected_text(m.settings.baud.to_string())
                    .show_ui(ui, |ui| {
                        for b in BAUDS {
                            ui.selectable_value(&mut set.baud, b, b.to_string());
                        }
                    })
                    .response
                    .labelled_by(label.id)
                    .on_hover_text(if self.live.is_some() {
                        "The baud of the line typed in: from the next Play on"
                    } else {
                        "The baud of the line typed in"
                    });
                lamp_ui(ui, "RX", rx, "A byte came in to the chip's RX");
                lamp_ui(ui, "TX", tx, "The chip sent a byte from its TX");
            });
            if let Some(baud) = running_baud {
                ui.label(
                    RichText::new(format!(
                        "This run types at {baud} Bd: the new baud is used from the next Play"
                    ))
                    .small()
                    .color(theme::WARN),
                );
            }
            ui.horizontal(|ui| {
                for view in View::ALL {
                    ui.selectable_value(&mut set.view, view, view.label());
                }
                ui.checkbox(&mut set.echo, "Echo")
                    .on_hover_text("Show what is typed, in orange");
                if ui.button("Clear").clicked() {
                    clear = true;
                }
                let (label, hint) = if popped {
                    ("Dock", "Back into the drawer")
                } else {
                    ("Pop out", "Pop the pane out into its own window")
                };
                if ui.button(label).on_hover_text(hint).clicked() {
                    pop = Some(!popped);
                }
            });
            ui.separator();
            // The line at the bottom, then the screen in the room left above it.
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                self.line_ui(ui, m, &mut set, popped);
                ui.separator();
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let rows = self.serial.rows(&m.part, &m.settings);
                    let placeholder = match self.serial.ran {
                        Ran::Nothing => {
                            Some(format!("Press Play: what {} sends shows here", m.part))
                        }
                        Ran::NotInTime => Some(NOT_IN_TIME.to_string()),
                        Ran::Live | Ran::Batch if rows.is_empty() => {
                            Some("Nothing received yet".to_string())
                        }
                        _ => None,
                    };
                    screen_ui(ui, ("serial screen", m.id, popped), rows, placeholder);
                });
            });
        });
        if clear {
            self.serial.terminal.clear_part(&m.part);
        }
        if let Some(pop) = pop {
            self.serial.panes.entry(m.id).or_default().popped = pop;
        }
        if set != m.settings {
            self.set_serial_settings(&m.part, set);
        }
    }

    /// A pane's line: type, choose the ending, Send; or why it cannot type.
    fn line_ui(&mut self, ui: &mut egui::Ui, m: &Monitor, set: &mut MonitorSettings, popped: bool) {
        let typing = self.serial_typing(&m.part);
        let mut send = false;
        ui.horizontal(|ui| match &typing {
            Err(why) => {
                ui.label(RichText::new(why).color(theme::WEAK));
            }
            Ok(_) => {
                let pane = self.serial.panes.entry(m.id).or_default();
                let field = ui.add(
                    egui::TextEdit::singleline(&mut pane.line)
                        .id_salt(("serial line text", m.id, popped))
                        .hint_text("Type, Enter to send")
                        .desired_width((ui.available_width() - 240.0).max(80.0)),
                );
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    send = true;
                    field.request_focus();
                }
                let label = ui.label(RichText::new("Ending").small().color(theme::WEAK));
                egui::ComboBox::from_id_salt(("serial ending", m.id, popped))
                    .width(100.0)
                    .selected_text(set.ending.label())
                    .show_ui(ui, |ui| {
                        for e in Ending::ALL {
                            ui.selectable_value(&mut set.ending, e, e.label());
                        }
                    })
                    .response
                    .labelled_by(label.id);
                if ui.button("Send").clicked() {
                    send = true;
                }
            }
        });
        if send {
            let line = std::mem::take(&mut self.serial.panes.entry(m.id).or_default().line);
            // The ending chosen in this frame counts.
            if set.ending != m.settings.ending {
                self.set_serial_settings(&m.part, *set);
            }
            if let Err(e) = self.send_serial(&m.part, &line) {
                self.status = Some(e);
            }
        }
    }

    /// The combined log of the shown panes.
    fn log_ui(&mut self, ui: &mut egui::Ui) {
        let rows = self.log_rows();
        let placeholder = match self.serial.ran {
            Ran::Nothing => Some("Press Play: what the chips send shows here".to_string()),
            Ran::NotInTime => Some(NOT_IN_TIME.to_string()),
            _ if rows.is_empty() => Some("Nothing received yet".to_string()),
            _ => None,
        };
        pane_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            screen_ui(ui, "serial log", rows, placeholder);
        });
    }

    /// The windows of the panes popped out. A window closed by its own ✕ docks its
    /// pane back.
    pub(super) fn serial_windows(&mut self, ctx: &egui::Context) {
        let popped: Vec<Monitor> = self
            .serial_monitors()
            .into_iter()
            .filter(|m| m.settings.shown && self.serial.panes.get(&m.id).is_some_and(|p| p.popped))
            .collect();
        for m in popped {
            let viewport = egui::ViewportId::from_hash_of(("serial window", m.id));
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("Serial monitor {} · {}", m.part, m.title))
                .with_inner_size(WINDOW)
                .with_min_inner_size(Vec2::new(PANE_WIDTH, 200.0));
            ctx.show_viewport_immediate(viewport, builder, |ui, class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    self.serial.panes.entry(m.id).or_default().popped = false;
                    return;
                }
                // Without windows of their own (a test's harness) it is drawn in a
                // window inside the main one, at a size of its own.
                if class == egui::ViewportClass::EmbeddedWindow {
                    ui.allocate_ui(WINDOW, |ui| {
                        ui.set_min_size(WINDOW);
                        self.pane_ui(ui, &m, true);
                    });
                    return;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::CHROME).inner_margin(8.0))
                    .show(ui, |ui| self.pane_ui(ui, &m, true));
            });
        }
    }

    /// A netlist open as text: the port picker, its output, and the line to send.
    fn picker_ui(&mut self, ui: &mut egui::Ui) {
        let ports = self.serial.ports();
        let chosen = self.serial.port();
        ui.horizontal(|ui| {
            let label = ui.label("Port");
            egui::ComboBox::from_id_salt("serial port")
                .selected_text(chosen.as_ref().map_or("none", |p| p.label.as_str()))
                .show_ui(ui, |ui| {
                    for p in &ports {
                        let selected = chosen.as_ref() == Some(p);
                        if ui.selectable_label(selected, &p.label).clicked() {
                            self.serial.port = Some(p.label.clone());
                        }
                    }
                })
                .response
                .labelled_by(label.id);
            ui.separator();
            let label = ui.label("Ending");
            egui::ComboBox::from_id_salt("serial ending")
                .selected_text(self.serial.ending.label())
                .show_ui(ui, |ui| {
                    for e in Ending::ALL {
                        ui.selectable_value(&mut self.serial.ending, e, e.label());
                    }
                })
                .response
                .labelled_by(label.id);
            if ui.button("Clear").clicked() {
                self.serial.terminal.clear();
            }
        });
        let typing = chosen.as_ref().and_then(|p| p.source.clone());
        let mut send = false;
        ui.horizontal(|ui| {
            let can = self.live.is_some() && typing.is_some();
            let field = ui.add_enabled(
                can,
                egui::TextEdit::singleline(&mut self.serial.line)
                    .hint_text(match (&self.live, &typing) {
                        (None, _) => "Press Play (F5) to type into it",
                        (Some(_), None) => "This port only sends",
                        (Some(_), Some(_)) => "Type a line, Enter to send",
                    })
                    .desired_width(ui.available_width() - 60.0),
            );
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
                field.request_focus();
            }
            if ui.add_enabled(can, egui::Button::new("Send")).clicked() {
                send = true;
            }
        });
        if send && let Some(port) = &chosen {
            let line = std::mem::take(&mut self.serial.line);
            if let Err(e) = self.send_serial(&port.label, &line) {
                self.status = Some(e);
            }
        }
        let text = chosen
            .as_ref()
            .and_then(|p| p.part.as_ref())
            .map(|part| self.serial.terminal.text(part))
            .unwrap_or_default();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if text.is_empty() {
                    ui.label(RichText::new("Nothing received yet").weak());
                } else {
                    ui.label(RichText::new(text).monospace());
                }
            });
    }
}

/// A pane's frame.
fn pane_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::SHEET)
        .stroke(egui::Stroke::new(1.0, theme::LINE))
        .corner_radius(4.0)
        .inner_margin(6.0)
}

/// A lamp, lit or not, and its name.
fn lamp_ui(ui: &mut egui::Ui, name: &str, lit: bool, hint: &str) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
    let color = if lit { theme::WARN } else { theme::LINE };
    ui.painter().circle_filled(rect.center(), 4.0, color);
    response.on_hover_text(hint);
    ui.label(RichText::new(name).small().color(theme::WEAK));
}

/// A screen of rows (typed ones in orange, the others in cyan), kept at its bottom as
/// rows come; `placeholder` in their place when it is given.
fn screen_ui(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    rows: Vec<(String, bool)>,
    placeholder: Option<String>,
) {
    if let Some(text) = placeholder {
        ui.label(RichText::new(text).color(theme::WEAK));
        return;
    }
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .id_salt(salt)
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .stick_to_bottom(true)
        .show_rows(ui, height, rows.len(), |ui, range| {
            for (text, typed) in &rows[range] {
                let color = if *typed { theme::ORANGE } else { theme::CYAN };
                ui.add(
                    egui::Label::new(RichText::new(text).monospace().color(color))
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            }
        });
}
