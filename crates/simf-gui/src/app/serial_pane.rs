//! The Serial monitor, a tab of the bottom drawer: a pane for each part of the schematic
//! that holds a microcontroller, side by side, with what its chip sends on its serial
//! lines (an ATmega328P's USART0; an ESP32-C3's USB Serial/JTAG, UART0 and UART1, a tab
//! each) and a line to type into its serial line; or one log of them all, in time order. A
//! netlist open as text has no parts: it keeps a port picker (its chips, and its
//! `uart()` sources to type into).

use std::collections::HashMap;

use eframe::egui::{self, RichText, Vec2};
use simf_schematic::ItemId;

use super::SimfApp;
use crate::run::{
    BAUDS, ChipLine, DEFAULT_BAUD, Ending, Line, Listening, MonitorSettings, Terminal, USART0,
    UsbLine, UsbLines, View, chip_lines, is_line, lamp, line_bytes, stamp, typed_line,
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
    /// The serial line chosen on its tabs (a chip of several), if one was.
    tab: Option<String>,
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
    /// A netlist open as text: the port chosen, the line being typed, and its ending.
    port: Option<SerialPort>,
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
    /// Which of its lines (`USART0`, `UART0` …).
    pub line: String,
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
    /// Its settings: the shown line's.
    pub settings: MonitorSettings,
    /// Its chips' serial lines: one tab each when there are several.
    pub lines: Vec<ChipLine>,
    /// The line shown (its tab), and what of it the settings are.
    pub line: ChipLine,
    /// The line its component's `[serial]` types into, as its tab is named (`USART0`,
    /// `UART0`), if it has one.
    pub channel: Option<String>,
    /// The baud that line starts at (its `[serial]`'s `baud`).
    pub baud: u32,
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
                line: u.line.clone(),
                source: Some(u.source.clone()),
            })
            .collect();
        for (part, chip, line) in self.terminal.ports() {
            // A part of several chips that sent: each is named, by its path in it.
            let several = self
                .terminal
                .ports()
                .any(|(p, c, _)| p.eq_ignore_ascii_case(part) && !c.eq_ignore_ascii_case(chip));
            let of = if several {
                format!("{part} {chip}")
            } else {
                part.to_string()
            };
            // An ATmega328P's one line is named by its part; an ESP32-C3's each by both.
            let label = if line == USART0 {
                of
            } else {
                format!("{of} {line}")
            };
            if !ports.iter().any(|p| p.label.eq_ignore_ascii_case(&label)) {
                ports.push(SerialPort {
                    label,
                    part: Some(part.to_string()),
                    line: format!("{chip} {line}"),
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
                    line: String::new(),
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
            .and_then(|c| {
                let same = |p: &&SerialPort| p.part == c.part && p.line == c.line;
                // A chip by itself: its label changes once another chip of its part sends,
                // and may be that one's in the next run.
                let chip = ports.iter().filter(|p| p.part.is_some()).find(same);
                chip.or_else(|| {
                    ports
                        .iter()
                        .find(|p| p.part.is_none() && p.label == c.label)
                })
                .cloned()
            })
            .or_else(|| ports.into_iter().next())
    }

    /// Part `part`'s lines of text on `line` as its pane shows them, one string each: in
    /// its view, what was typed (with Echo) after `> `.
    fn rows(&self, part: &str, line: &str, settings: &MonitorSettings) -> Vec<(String, bool)> {
        self.terminal
            .lines(part, line, settings.echo)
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
                let lines = chip_lines(&def);
                if lines.is_empty() {
                    return None;
                }
                let channel = typed_line(&def, &lines).map(|l| l.tab.clone());
                let baud = def.serial.as_ref().map_or(DEFAULT_BAUD, |s| s.baud);
                let line = self.shown_line(part, &lines, channel.as_deref());
                Some(Monitor {
                    id: part.id,
                    part: part.name.clone(),
                    title: def.title.clone(),
                    settings: MonitorSettings::of_line(&part.settings, &line.key, baud).0,
                    lines,
                    line,
                    channel,
                    baud,
                })
            })
            .collect()
    }

    /// The line part `part`'s pane shows, of its chips' `lines`: the one chosen on its
    /// tabs; else the first that sent in the last run; else the one its `[serial]`
    /// types into (`channel`); else the first.
    fn shown_line(
        &self,
        part: &simf_schematic::Part,
        lines: &[ChipLine],
        channel: Option<&str>,
    ) -> ChipLine {
        let find = |tab: &str| lines.iter().find(|l| l.tab.eq_ignore_ascii_case(tab));
        let chosen = self.serial.panes.get(&part.id);
        chosen
            .and_then(|p| p.tab.as_deref())
            .and_then(find)
            .or_else(|| self.serial.terminal.first_sent(&part.name, lines))
            .or_else(|| channel.and_then(find))
            .unwrap_or(&lines[0])
            .clone()
    }

    /// The serial lines of part `part`'s chips, as its pane's tabs name them (one, with
    /// no tabs, for an ATmega328P).
    pub fn serial_lines(&self, part: &str) -> Vec<String> {
        self.serial_monitor(part)
            .map(|m| m.lines.into_iter().map(|l| l.tab).collect())
            .unwrap_or_default()
    }

    /// The line part `part`'s pane shows (its tab), if it has a pane.
    pub fn serial_line(&self, part: &str) -> Option<String> {
        self.serial_monitor(part).map(|m| m.line.tab)
    }

    /// Shows line `line` (a tab's name, in any case) in part `part`'s pane: whether it
    /// has one.
    pub fn select_serial_line(&mut self, part: &str, line: &str) -> bool {
        let Some(m) = self.serial_monitor(part) else {
            return false;
        };
        let Some(l) = m.lines.iter().find(|l| l.tab.eq_ignore_ascii_case(line)) else {
            return false;
        };
        self.serial.panes.entry(m.id).or_default().tab = Some(l.tab.clone());
        true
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

    /// [`SimfApp::monitor_warnings`], each with its part: its own settings', then each
    /// of its lines' (an ESP32-C3's `serial.uart0.…`).
    pub(super) fn monitor_problems(&self) -> Vec<(ItemId, String)> {
        let mut found = Vec::new();
        for m in self.serial_monitors() {
            let Some(part) = self.document.schematic().part(m.id) else {
                continue;
            };
            let mut problems = MonitorSettings::from_map(&part.settings).1;
            for line in m.lines.iter().filter(|l| !l.key.is_empty()) {
                problems.extend(MonitorSettings::of_line(&part.settings, &line.key, m.baud).1);
            }
            problems.extend(crate::run::serial::unused_keys(&part.settings, &m.lines));
            found.extend(
                problems
                    .into_iter()
                    .map(|p| (m.id, format!("{}: {p}", m.part))),
            );
        }
        found
    }

    /// Sets the monitor settings of the line part `part`'s pane shows: saved with the
    /// schematic, no step of undo, as a scope's knobs are. Whether there is such a pane.
    pub fn set_serial_settings(&mut self, part: &str, settings: MonitorSettings) -> bool {
        let Some(monitor) = self.serial_monitor(part) else {
            return false;
        };
        let Some(map) = self
            .document
            .schematic()
            .part(monitor.id)
            .map(|p| settings.written_line(&p.settings, &monitor.line.key, monitor.baud))
        else {
            return false;
        };
        self.document.set_settings(monitor.id, map);
        true
    }

    /// Sets the baud of the line part `part`'s pane shows, from the next live run on.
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

    /// What part `part`'s chip sent in the last run on the line its pane shows, as the
    /// monitor's text shows it (no echo).
    pub fn serial_output(&self, part: &str) -> String {
        match self.serial_line(part) {
            Some(line) => self.serial_output_on(part, &line),
            None => self.serial.terminal.text(part, USART0),
        }
    }

    /// What part `part`'s chip sent in the last run on its line `line` (`UART0`).
    pub fn serial_output_on(&self, part: &str, line: &str) -> String {
        self.serial.terminal.text(part, line)
    }

    /// Part `part`'s pane as it reads: a row a line, in its view, with Echo's lines
    /// after `> `.
    pub fn serial_screen(&self, part: &str) -> String {
        let (line, settings) = self
            .serial_monitor(part)
            .map_or((USART0.into(), MonitorSettings::default()), |m| {
                (m.line.tab, m.settings)
            });
        let rows: Vec<String> = self
            .serial
            .rows(part, &line, &settings)
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        rows.join("\n")
    }

    /// The combined log as it reads: the shown panes' lines in time order, each after
    /// its time and part (and its serial line, for a chip of several), in columns
    /// (`    12.304 ms  XU1  › boot ok`).
    pub fn serial_log(&self) -> String {
        self.log_rows()
            .into_iter()
            .map(|(r, _)| r)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The combined log's rows, each with whether it was typed.
    fn log_rows(&self) -> Vec<(String, bool)> {
        // Every line of each shown pane, with its own settings and its name in the log.
        let mut lines: Vec<(String, String, MonitorSettings, String)> = Vec::new();
        for m in self
            .serial_monitors()
            .into_iter()
            .filter(|m| m.settings.shown)
        {
            let map = self
                .document
                .schematic()
                .part(m.id)
                .map(|p| p.settings.clone())
                .unwrap_or_default();
            for line in &m.lines {
                let settings = MonitorSettings::of_line(&map, &line.key, m.baud).0;
                let name = if m.lines.len() > 1 {
                    format!("{} {}", m.part, line.tab)
                } else {
                    m.part.clone()
                };
                lines.push((m.part.clone(), line.tab.clone(), settings, name));
            }
        }
        let wanted: Vec<(&str, &str, bool)> = lines
            .iter()
            .map(|(part, line, s, _)| (part.as_str(), line.as_str(), s.echo))
            .collect();
        let width = lines
            .iter()
            .map(|(_, _, _, name)| name.chars().count())
            .max()
            .unwrap_or(0);
        let merged = self.serial.terminal.merged(&wanted);
        // The times right-aligned to the longest (a run of minutes has more digits).
        let stamps: Vec<String> = merged.iter().map(|(_, _, l)| stamp(l.time)).collect();
        let time_width = stamps.iter().map(String::len).max().unwrap_or(0);
        merged
            .into_iter()
            .zip(stamps)
            .flat_map(|((part, line_name, line), stamp)| {
                let (view, name) = lines
                    .iter()
                    .find(|(p, l, _, _)| {
                        p.eq_ignore_ascii_case(part) && l.eq_ignore_ascii_case(line_name)
                    })
                    .map_or((View::Text, part), |(_, _, s, name)| {
                        (s.view, name.as_str())
                    });
                // A line's next rows under its first, with no time or part.
                rows_of(&line, view)
                    .into_iter()
                    .enumerate()
                    .map(|(k, r)| {
                        let row = if k == 0 {
                            format!("{stamp:>time_width$}  {name:<width$} › {r}")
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

    /// Whether the RX and TX lamps of the line part `part`'s pane shows are lit: while a
    /// live run goes on, for [`LAMP_SECONDS`](crate::run::LAMP_SECONDS) of its time
    /// after the chip received or sent a byte on it.
    pub fn serial_lamps(&self, part: &str) -> (bool, bool) {
        let line = self.serial_line(part).unwrap_or(USART0.into());
        let now = self.live_status().map(|s| s.time);
        let lit = |last: Option<f64>| now.is_some_and(|t| lamp(last, t));
        (
            lit(self.serial.terminal.last_received(part, &line)),
            lit(self.serial.terminal.last_sent(part, &line)),
        )
    }

    /// Forgets what part `part`'s pane shows on its line (its Clear key).
    pub fn clear_serial(&mut self, part: &str) {
        let line = self.serial_line(part).unwrap_or(USART0.into());
        self.serial.terminal.clear_part(part, &line);
    }

    /// Whether the line part `part`'s pane shows can be typed into now: the source that
    /// types into it, or why it cannot (`Press Play to type`; `RX (pd0) is wired to …`;
    /// an ESP32-C3's lines its `[serial]` does not type into only listen).
    pub fn serial_typing(&self, part: &str) -> Result<String, String> {
        if let Some(m) = self.serial_monitor(part)
            && m.lines.len() > 1
            && !m
                .channel
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(&m.line.tab))
        {
            return Err(listen_only(&m.line.tab, m.channel.as_deref()));
        }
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
    /// a schematic, the line a part's pane shows (its ending, and kept for its Echo);
    /// for a netlist open as text, a port of the picker (its ending).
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
        self.serial
            .terminal
            .typed(&monitor.part, &monitor.line.tab, now, &bytes);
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
                    "No microcontroller on the schematic: place an Arduino Uno, an \
                     ATmega328P, an ESP32-C3 DevKit or an ESP32-C3, and press Play to \
                     see what it sends.",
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
            .filter(|u| u.line.eq_ignore_ascii_case(&m.line.tab))
            .map(|u| u.baud)
            .filter(|&b| b != m.settings.baud);
        // A line SimF types into has a baud; one that only listens shows bytes as they come.
        let types = m.lines.len() == 1
            || m.channel
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(&m.line.tab));
        let mut clear = false;
        let mut pop = None;
        let mut tab = None;
        pane_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            // The part, its line's baud and the lamps; then how it shows, and the keys.
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(format!("{} · {}", m.part, m.title)).strong())
                        .truncate(),
                );
                if types {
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
                }
                lamp_ui(ui, "RX", rx, "A byte came in to the chip's RX");
                lamp_ui(ui, "TX", tx, "The chip sent a byte from its TX");
            });
            // A chip of several lines: a tab each.
            if m.lines.len() > 1 {
                ui.horizontal(|ui| {
                    for l in &m.lines {
                        let sent = !self.serial.terminal.bytes(&m.part, &l.tab).is_empty();
                        let text = if sent {
                            RichText::new(&l.tab).strong()
                        } else {
                            RichText::new(&l.tab)
                        };
                        if ui
                            .selectable_label(l.tab == m.line.tab, text)
                            .on_hover_text(if sent {
                                format!("{}'s {}: it sent something", m.part, l.tab)
                            } else {
                                format!("{}'s {}", m.part, l.tab)
                            })
                            .clicked()
                        {
                            tab = Some(l.tab.clone());
                        }
                    }
                });
            }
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
                    let rows = self.serial.rows(&m.part, &m.line.tab, &m.settings);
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
            self.serial.terminal.clear_part(&m.part, &m.line.tab);
        }
        if let Some(pop) = pop {
            self.serial.panes.entry(m.id).or_default().popped = pop;
        }
        if let Some(tab) = tab {
            self.serial.panes.entry(m.id).or_default().tab = Some(tab);
            return;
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
                            self.serial.port = Some(p.clone());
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
            .and_then(|p| Some(self.serial.terminal.text(p.part.as_ref()?, &p.line)))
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

/// Why a line of a chip of several only listens: one its `[serial]` does not type into.
fn listen_only(line: &str, typed: Option<&str>) -> String {
    if line.ends_with(simf_esp32c3::SERIAL_LINES[0]) {
        "SimF does not type into the USB Serial/JTAG yet: this line only listens".into()
    } else if let Some(typed) = typed.filter(|_| !is_line(line)) {
        format!("This part's serial line goes to {typed}: {line} only listens")
    } else {
        format!("The program picks {line}'s pins as it runs: this line only listens")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_netlist_s_picker_names_the_chips_of_a_part_of_several() {
        let mut pane = SerialPane::default();
        let sent = |time: f64, chip: &str| simf_core::Event {
            time,
            sweep: None,
            what: format!("{chip} USART0 sent 0x68 'h'"),
        };
        let labels = |pane: &SerialPane| -> Vec<String> {
            pane.ports().into_iter().map(|p| p.label).collect()
        };
        pane.terminal
            .feed(&[sent(1.0, "X1:chip"), sent(2.0, "X2:a:chip")]);
        assert_eq!(labels(&pane), ["X1", "X2"]);
        pane.port = Some(pane.ports()[1].clone());
        // Another chip of X2: both are named, and the one chosen stays.
        pane.terminal.feed(&[sent(3.0, "X2:b:chip")]);
        assert_eq!(labels(&pane), ["X1", "X2 a:chip", "X2 b:chip"]);
        assert_eq!(pane.port().unwrap().label, "X2 a:chip");
        // A run where the other sends first, under the label the chosen one had.
        pane.terminal.clear();
        pane.port.as_mut().unwrap().label = "X2".into();
        pane.terminal
            .feed(&[sent(1.0, "X2:b:chip"), sent(2.0, "X1:chip")]);
        assert_eq!(labels(&pane), ["X2", "X1"]);
        assert_ne!(pane.port.clone(), Some(pane.ports()[0].clone()));
        pane.terminal.feed(&[sent(3.0, "X2:a:chip")]);
        assert_eq!(pane.port().unwrap().label, "X2 a:chip");
        for p in pane.ports() {
            assert_eq!(
                pane.terminal.text(&p.part.unwrap(), &p.line),
                "h",
                "{}",
                p.label
            );
        }
    }
}
