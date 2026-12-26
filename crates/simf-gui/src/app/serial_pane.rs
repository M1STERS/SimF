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
    UsbLine, UsbLines, View, chip_gpios, chip_lines, has_baud, is_line, is_uart1, lamp, line_bytes,
    stamp, typed_line,
};
use crate::theme::{self, Palette};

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
    /// The ESP32-C3s' pins that were.
    busy: Vec<Listening>,
    /// The `uart()` sources of the last live run (the serial lines' too).
    pub(super) sources: Vec<String>,
    /// Its chips with a computer on their USB Serial/JTAG (`XU1:chip`).
    pub(super) usb_chips: Vec<String>,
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
    /// The chip (`X1:chip`) whose USB Serial/JTAG it types into.
    pub usb: Option<String>,
}

/// Where a line's typed bytes go.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Way {
    /// A `uart()` source.
    Source(String),
    /// The computer on a chip's USB port.
    Usb(String),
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
    /// The GPIOs the line shown can be typed into on, for an ESP32-C3's UART1; else none.
    pub gpios: Vec<u8>,
    /// The chip shown, as a run names it (`XU1:chip`).
    chip: String,
    /// Whether the part is a board, whose USB connector goes to a USB-to-UART chip.
    board: bool,
}

impl Monitor {
    /// Whether part `part`'s pin, which is the GPIOs `on` of its chips, is GPIO`pin` of
    /// the chip shown.
    fn is_on(&self, part: &str, on: &[(String, u8)], pin: u8) -> bool {
        part.eq_ignore_ascii_case(&self.part)
            && on.iter().any(|(c, n)| *n == pin && *c == self.line.chip)
    }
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
        self.busy = lines.busy;
        self.sources.clear();
        self.usb_chips.clear();
        self.ran = Ran::Live;
    }

    /// Reads what the chips sent in a finished run from Run for… or Run: a run in time
    /// shows its first dataset's text; any other shows none.
    pub(super) fn after_batch(
        &mut self,
        simulation: &simf_netlist::Simulation,
        names: Vec<(String, String)>,
        bauds: Vec<(String, String, u32)>,
    ) {
        self.terminal.clear();
        self.terminal.name_parts(names);
        self.terminal.listen(bauds);
        self.usb.clear();
        self.listening.clear();
        self.busy.clear();
        self.sources.clear();
        self.usb_chips.clear();
        let dataset = simulation.runs.first().and_then(|r| r.datasets.first());
        match dataset {
            Some(d) if d.analysis == simf_core::AnalysisKind::Transient => {
                self.terminal.feed(&d.events);
                self.terminal.settle(f64::INFINITY);
                self.ran = Ran::Batch;
            }
            _ => self.ran = Ran::NotInTime,
        }
    }

    /// The ports of a netlist open as text: each chip with a serial line, then each
    /// other chip that sent or has a computer on its USB port, then each other `uart()`
    /// source.
    pub(super) fn ports(&self) -> Vec<SerialPort> {
        let mut ports: Vec<SerialPort> = self
            .usb
            .iter()
            .map(|u| SerialPort {
                label: u.part.clone(),
                part: Some(u.part.clone()),
                line: u.line.clone(),
                source: Some(u.source.clone()),
                usb: None,
            })
            .collect();
        const USB: &str = simf_esp32c3::SERIAL_LINES[0];
        let mut chips: Vec<(&str, &str, &str)> = self.terminal.ports().collect();
        for who in &self.usb_chips {
            let (part, chip) = who.split_once(':').unwrap_or((who, ""));
            let known = chips.iter().any(|(p, c, l)| {
                p.eq_ignore_ascii_case(part) && c.eq_ignore_ascii_case(chip) && *l == USB
            });
            if !known {
                chips.push((part, chip, USB));
            }
        }
        for &(part, chip, line) in &chips {
            // A part of several chips that sent: each is named, by its path in it.
            let several = chips
                .iter()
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
                    usb: self
                        .usb_chips
                        .iter()
                        .find(|w| line == USB && w.eq_ignore_ascii_case(&format!("{part}:{chip}")))
                        .cloned(),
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
                    usb: None,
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
                    gpios: if is_uart1(&line) {
                        let gpios = chip_gpios(&def, &line.chip);
                        gpios.into_iter().map(|(n, _)| n).collect()
                    } else {
                        Vec::new()
                    },
                    chip: format!("{}:{}", part.netlist_name(), line.chip),
                    board: def.serial.as_ref().is_some_and(|s| !s.only_if_free),
                    lines,
                    line,
                    channel,
                    baud,
                })
            })
            .collect()
    }

    /// The baud each line of each pane's chips is read at: its own setting, or its
    /// component's. Not a USB line's, which has none.
    pub(super) fn serial_bauds(&self) -> Vec<(String, String, u32)> {
        let mut bauds = Vec::new();
        for m in self.serial_monitors() {
            let Some(part) = self.document.schematic().part(m.id) else {
                continue;
            };
            for line in m.lines.iter().filter(|l| has_baud(&l.tab)) {
                let baud = MonitorSettings::of_line(&part.settings, &line.key, m.baud)
                    .0
                    .baud;
                bauds.push((m.part.clone(), line.tab.clone(), baud));
            }
        }
        bauds
    }

    /// The line part `part`'s pane shows, of its chips' `lines`: the one chosen on its
    /// tabs; else, once some have sent in the last run, the one its `[serial]` types into
    /// (`channel`, a board's USB connector's) if it has, or the first that did; else
    /// `channel`; else the first.
    fn shown_line(
        &self,
        part: &simf_schematic::Part,
        lines: &[ChipLine],
        channel: Option<&str>,
    ) -> ChipLine {
        let find = |tab: &str| lines.iter().find(|l| l.tab.eq_ignore_ascii_case(tab));
        let chosen = self.serial.panes.get(&part.id);
        let terminal = &self.serial.terminal;
        chosen
            .and_then(|p| p.tab.as_deref())
            .and_then(find)
            .or_else(|| {
                channel
                    .and_then(find)
                    .filter(|l| terminal.last_sent(&part.name, &l.tab).is_some())
            })
            .or_else(|| terminal.first_sent(&part.name, lines))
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
            problems.extend(self.rx_problems(part, &m));
            found.extend(
                problems
                    .into_iter()
                    .map(|p| (m.id, format!("{}: {p}", m.part))),
            );
        }
        found
    }

    /// The UART1 pins in part `part`'s settings that are on none of its pins.
    fn rx_problems(&self, part: &simf_schematic::Part, m: &Monitor) -> Vec<String> {
        let simf_schematic::PartKind::Component(name) = &part.kind else {
            return Vec::new();
        };
        let Ok(def) = self.catalog.component(name) else {
            return Vec::new();
        };
        let mut problems = Vec::new();
        for line in m.lines.iter().filter(|l| is_uart1(l)) {
            let settings = MonitorSettings::of_line(&part.settings, &line.key, m.baud).0;
            if let Some(n) = settings.rx
                && !chip_gpios(&def, &line.chip).iter().any(|(g, _)| *g == n)
            {
                problems.push(format!(
                    "`serial.{}.rx` is `gpio{n}`, which UART1 cannot be typed into on here: \
                     it is on no pin of this part, or the flash's",
                    line.key
                ));
            }
        }
        problems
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

    /// Sets the baud of the line part `part`'s pane shows: what the chip sends is read at
    /// it, and what is typed sent at it, from now on.
    pub fn set_serial_baud(&mut self, part: &str, baud: u32) -> bool {
        let Some(monitor) = self.serial_monitor(part) else {
            return false;
        };
        self.stay_on_line(&monitor);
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

    /// Keeps the pane of `m` on the line it shows, as a click on its tab does: once it is
    /// typed into, set or cleared, another line that sends does not take its place.
    fn stay_on_line(&mut self, m: &Monitor) {
        self.serial.panes.entry(m.id).or_default().tab = Some(m.line.tab.clone());
    }

    /// Forgets what part `part`'s pane shows on its line (its Clear key).
    pub fn clear_serial(&mut self, part: &str) {
        if let Some(m) = self.serial_monitor(part) {
            self.stay_on_line(&m);
        }
        let line = self.serial_line(part).unwrap_or(USART0.into());
        self.serial.terminal.clear_part(part, &line);
    }

    /// Whether the line part `part`'s pane shows can be typed into now: the source that
    /// types into it, or the chip whose USB port it is; or why it cannot (`Press Play to
    /// type`; `RX (pd0) is wired to …`; `UART1 receives on GPIO5.`, with a proposal:
    /// [`SimfApp::serial_proposal`]).
    pub fn serial_typing(&self, part: &str) -> Result<String, String> {
        let m = self
            .serial_monitor(part)
            .ok_or_else(|| format!("{part} has no serial line to type into"))?;
        self.way(&m).map(|way| match way {
            Way::Source(name) | Way::Usb(name) => name,
        })
    }

    /// The way into the line `m` shows, or why there is none.
    fn way(&self, m: &Monitor) -> Result<Way, String> {
        let press = || Err("Press Play to type".to_string());
        let line = |found: Option<&UsbLine>| found.map(|u| Way::Source(u.source.clone()));
        let of_part = |part: &str| part.eq_ignore_ascii_case(&m.part);
        let usb = m.line.line == simf_esp32c3::SERIAL_LINES[0];
        let is_channel =
            (m.channel.as_deref()).is_some_and(|c| c.eq_ignore_ascii_case(&m.line.tab));
        if !usb && !is_uart1(&m.line) {
            if m.lines.len() > 1 && !is_channel {
                return Err(listen_only(&m.line.tab, m.channel.as_deref()));
            }
            if self.live.is_none() {
                return press();
            }
            // The component's own line, not UART1's.
            let own = |tab: &str| m.lines.len() == 1 || tab.eq_ignore_ascii_case(&m.line.tab);
            if let Some(way) = line(
                self.serial
                    .usb
                    .iter()
                    .find(|u| of_part(&u.part) && own(&u.line)),
            ) {
                return Ok(way);
            }
            return Err(self
                .serial
                .listening
                .iter()
                .find(|l| of_part(&l.part))
                .map(Listening::reason)
                .unwrap_or_else(|| format!("{} has no serial line to type into", m.part)));
        }
        let Some(status) = self.live_status() else {
            return press();
        };
        if usb {
            if let Some(chip) =
                (self.serial.usb_chips.iter()).find(|c| c.eq_ignore_ascii_case(&m.chip))
            {
                return Ok(Way::Usb(chip.clone()));
            }
            return Err(if status.state == crate::run::State::Starting {
                "The run is starting".into()
            } else if m.board {
                format!(
                    "The board's USB connector goes to its USB-to-UART bridge: type into {}",
                    m.channel.as_deref().unwrap_or("its serial line")
                )
            } else {
                "No computer is on the chip's USB port (usb=0): this line only listens".into()
            });
        }
        // UART1, on the pin the program uses, or the one set until it says.
        let uses = self.serial.terminal.receives_on(&m.part, &m.line.tab);
        let Some(pin) = uses.or(m.settings.rx) else {
            return Err("Choose UART1's RX pin, or wait for the program to set UART1 up".into());
        };
        if let Some(way) = line(self.line_on(m, pin)) {
            return Ok(way);
        }
        if let Some(l) = self.wired(m, pin) {
            return Err(l.reason());
        }
        Err(match (uses, m.settings.rx) {
            (Some(_), _) if !m.gpios.contains(&pin) => {
                format!(
                    "UART1 receives on GPIO{pin}, on no pin of this part it can be typed into on"
                )
            }
            (Some(_), Some(set)) if set != pin => {
                format!("UART1 receives on GPIO{pin}, not on GPIO{set}.")
            }
            (Some(_), _) => format!("UART1 receives on GPIO{pin}."),
            (None, _) => format!("GPIO{pin} is typed into from the next Play on"),
        })
    }

    /// The last live run's line on GPIO`pin` of the chip `m` shows, if it has one.
    fn line_on(&self, m: &Monitor, pin: u8) -> Option<&UsbLine> {
        (self.serial.usb.iter()).find(|u| m.is_on(&u.part, &u.on, pin))
    }

    /// GPIO`pin` of the chip `m` shows, if the last live run had it wired to something.
    fn wired(&self, m: &Monitor, pin: u8) -> Option<&Listening> {
        (self.serial.busy.iter()).find(|l| m.is_on(&l.part, &l.on, pin))
    }

    /// The pin to propose for typing into the line `m` shows: the one its program
    /// receives on with UART1, when this run has no line there but the next can.
    fn proposed(&self, m: &Monitor) -> Option<u8> {
        if !is_uart1(&m.line) {
            return None;
        }
        let pin = self.serial.terminal.receives_on(&m.part, &m.line.tab)?;
        let there = self.line_on(m, pin).is_some() || self.wired(m, pin).is_some();
        (m.gpios.contains(&pin) && !there).then_some(pin)
    }

    /// The pin part `part`'s pane proposes to type into UART1 on (`Type into GPIO5`), if
    /// it does.
    pub fn serial_proposal(&self, part: &str) -> Option<u8> {
        self.serial_monitor(part).and_then(|m| self.proposed(&m))
    }

    /// Takes what part `part`'s pane proposes: sets the pin, saved with the part, and
    /// restarts the live run, if one goes on, with the line there. Whether it proposed one.
    pub fn accept_serial_proposal(&mut self, part: &str) -> bool {
        let Some(m) = self.serial_monitor(part) else {
            return false;
        };
        let Some(pin) = self.proposed(&m) else {
            return false;
        };
        // The restart forgets what the panes' tabs were chosen from.
        self.select_serial_line(&m.part, &m.line.tab);
        let settings = MonitorSettings {
            rx: Some(pin),
            ..m.settings
        };
        self.set_serial_settings(&m.part, settings);
        if self.live.is_some() {
            self.live = None;
            self.play_again();
            if self.live.is_some() {
                self.status = Some(format!("Typing into {}'s GPIO{pin}: run restarted", m.part));
            }
        }
        true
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
            if let Some(chip) = &port.usb {
                return live
                    .job
                    .type_usb(chip, &line_bytes(text, self.serial.ending));
            }
            let source = port
                .source
                .as_ref()
                .ok_or_else(|| format!("`{}` only sends: nothing types into it", port.label))?;
            return live
                .job
                .type_bytes(source, &line_bytes(text, self.serial.ending), None);
        }
        let monitor = self
            .serial_monitor(port)
            .ok_or_else(|| format!("`{port}` has no Serial monitor"))?;
        let way = self.way(&monitor)?;
        let bytes = line_bytes(text, monitor.settings.ending);
        match way {
            // At the monitor's baud as it is now, as a serial port would.
            Way::Source(source) => {
                live.job
                    .type_bytes(&source, &bytes, Some(monitor.settings.baud))?;
            }
            Way::Usb(chip) => live.job.type_usb(&chip, &bytes)?,
        }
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
        let colors = theme::of(ui.ctx());
        if self.text.is_some() {
            self.picker_ui(ui);
            return;
        }
        let monitors = self.serial_monitors();
        if monitors.is_empty() {
            ui.label(
                RichText::new(
                    "No microcontroller on the schematic: place an Arduino board, an \
                     ESP32 board or a bare chip, and press Play to see what it \
                     sends.",
                )
                .color(colors.weak),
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
            ui.label(RichText::new("No pane shown: tick one below.").color(colors.weak));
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
        let colors = theme::of(ui.ctx());
        pane_frame(&theme::of(ui.ctx())).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.label(
                RichText::new(format!("{}'s monitor is in its own window.", m.part))
                    .color(colors.weak),
            );
            if ui.button("Dock").clicked() {
                self.serial.panes.entry(m.id).or_default().popped = false;
            }
        });
    }

    /// One pane: its header, its screen and its line; in its own window (`popped`) or
    /// in the drawer.
    fn pane_ui(&mut self, ui: &mut egui::Ui, m: &Monitor, popped: bool) {
        let colors = theme::of(ui.ctx());
        let mut set = m.settings;
        let (rx, tx) = self.serial_lamps(&m.part);
        let mut clear = false;
        let mut pop = None;
        let mut tab = None;
        pane_frame(&theme::of(ui.ctx())).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            // The part, its line's baud and the lamps; then how it shows, and the keys.
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(format!("{} · {}", m.part, m.title)).strong())
                        .truncate(),
                );
                if has_baud(&m.line.tab) {
                    let label = ui.label(RichText::new("Baud").small().color(colors.weak));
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
                        .on_hover_text(
                            "The monitor's baud: set it to the chip's own (its \
                             Serial.begin), or its text comes out wrong",
                        );
                }
                if is_uart1(&m.line) {
                    let label = ui.label(RichText::new("RX pin").small().color(colors.weak));
                    let name = |rx: Option<u8>| rx.map_or("none".into(), |n| format!("GPIO{n}"));
                    egui::ComboBox::from_id_salt(("serial rx", m.id, popped))
                        .width(70.0)
                        .selected_text(name(m.settings.rx))
                        .show_ui(ui, |ui| {
                            for rx in std::iter::once(None).chain(m.gpios.iter().map(|&n| Some(n)))
                            {
                                ui.selectable_value(&mut set.rx, rx, name(rx));
                            }
                        })
                        .response
                        .labelled_by(label.id)
                        .on_hover_text(
                            "The pin UART1 is typed into on, from the next Play: the one \
                             the program gives UART1's RX",
                        );
                }
                lamp_ui(ui, "RX", rx, "A byte came in to the chip's RX");
                lamp_ui(ui, "TX", tx, "The chip sent a byte from its TX");
            });
            // A chip of several lines: a tab each.
            if m.lines.len() > 1 {
                ui.horizontal(|ui| {
                    for l in &m.lines {
                        let sent = self.serial.terminal.last_sent(&m.part, &l.tab).is_some();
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
            self.clear_serial(&m.part);
        }
        if let Some(pop) = pop {
            self.serial.panes.entry(m.id).or_default().popped = pop;
        }
        if let Some(tab) = tab {
            self.serial.panes.entry(m.id).or_default().tab = Some(tab);
            return;
        }
        if set != m.settings {
            self.stay_on_line(m);
            self.set_serial_settings(&m.part, set);
        }
    }

    /// A pane's line: type, choose the ending, Send; or why it cannot type.
    fn line_ui(&mut self, ui: &mut egui::Ui, m: &Monitor, set: &mut MonitorSettings, popped: bool) {
        let colors = theme::of(ui.ctx());
        let typing = self.way(m);
        let proposed = self.proposed(m);
        let mut accept = false;
        let mut send = false;
        ui.horizontal(|ui| match &typing {
            Err(why) => {
                ui.label(RichText::new(why).color(colors.weak));
                if let Some(pin) = proposed {
                    accept = ui
                        .button(format!("Type into GPIO{pin}"))
                        .on_hover_text(
                            "Sets UART1's RX pin, saved with the part, and restarts the run",
                        )
                        .clicked();
                }
            }
            Ok(_) => {
                let pane = self.serial.panes.entry(m.id).or_default();
                let field = ui.add(
                    egui::TextEdit::singleline(&mut pane.line)
                        .id_salt(("serial line text", m.id, popped))
                        .hint_text("Type, Enter to send")
                        .desired_width((ui.available_width() - 240.0).max(80.0)),
                );
                if field.changed() {
                    pane.tab = Some(m.line.tab.clone());
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    send = true;
                    field.request_focus();
                }
                let label = ui.label(RichText::new("Ending").small().color(colors.weak));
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
        if accept {
            self.accept_serial_proposal(&m.part);
            // The settings the frame began with are not this run's any more.
            *set = self.serial_monitor(&m.part).map_or(*set, |m| m.settings);
        }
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
        pane_frame(&theme::of(ui.ctx())).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            screen_ui(ui, "serial log", rows, placeholder);
        });
    }

    /// The windows of the panes popped out. A window closed by its own ✕ docks its
    /// pane back.
    pub(super) fn serial_windows(&mut self, ctx: &egui::Context) {
        let colors = theme::of(ctx);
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
                    .frame(egui::Frame::new().fill(colors.chrome).inner_margin(8.0))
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
        let typing = (chosen.as_ref()).and_then(|p| p.source.clone().or(p.usb.clone()));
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
pub(super) fn pane_frame(colors: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(colors.sheet)
        .stroke(egui::Stroke::new(1.0, colors.line))
        .corner_radius(4.0)
        .inner_margin(6.0)
}

/// A lamp, lit or not, and its name.
fn lamp_ui(ui: &mut egui::Ui, name: &str, lit: bool, hint: &str) {
    let colors = theme::of(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
    let color = if lit { colors.warn } else { colors.line };
    ui.painter().circle_filled(rect.center(), 4.0, color);
    response.on_hover_text(hint);
    ui.label(RichText::new(name).small().color(colors.weak));
}

/// A screen of rows (typed ones in orange, the others in cyan), kept at its bottom as
/// rows come; `placeholder` in their place when it is given.
fn screen_ui(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    rows: Vec<(String, bool)>,
    placeholder: Option<String>,
) {
    let colors = theme::of(ui.ctx());
    if let Some(text) = placeholder {
        ui.label(RichText::new(text).color(colors.weak));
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
                let color = if *typed { colors.touch } else { colors.told };
                ui.add(
                    egui::Label::new(RichText::new(text).monospace().color(color))
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            }
        });
}

/// Why a line of a chip of several only listens: one its `[serial]` does not type into.
fn listen_only(line: &str, typed: Option<&str>) -> String {
    if let Some(typed) = typed.filter(|_| !is_line(line)) {
        format!("This part's serial line goes to {typed}: {line} only listens")
    } else {
        format!("Nothing types into {line}: this line only listens")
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

    /// The window on a Mega, and what its chip's `line` sends.
    fn mega() -> SimfApp {
        let text =
            "format = 1\n[[part]]\nname = \"M\"\ncomponent = \"arduino_mega\"\nat = [0, 0]\n";
        let name = format!(
            "simf-gui-pane-{}-{:?}.simf",
            std::process::id(),
            std::thread::current().id()
        );
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, text).unwrap();
        let app = SimfApp::from_path(&path, Vec::new()).unwrap();
        std::fs::remove_file(&path).unwrap();
        app
    }

    fn sends(app: &mut SimfApp, time: f64, line: &str) {
        app.serial.terminal.feed(&[simf_core::Event {
            time,
            sweep: None,
            what: format!("XM:mcu:chip {line} sent 0x68 'h'"),
        }]);
    }

    fn line(app: &SimfApp) -> String {
        app.serial_line(&app.serial_monitors()[0].part).unwrap()
    }

    #[test]
    fn a_pane_opens_on_its_usb_line_or_else_on_the_first_that_sent() {
        let mut app = mega();
        app.serial
            .terminal
            .name_parts(vec![("XM".into(), "M".into())]);
        assert_eq!(line(&app), "USART0");
        sends(&mut app, 1.0, "USART2");
        sends(&mut app, 2.0, "USART1");
        assert_eq!(line(&app), "USART2");
        sends(&mut app, 3.0, "USART0");
        assert_eq!(line(&app), "USART0");
    }

    #[test]
    fn a_pane_cleared_or_set_stays_on_its_line() {
        let named = |app: &mut SimfApp| {
            app.serial
                .terminal
                .name_parts(vec![("XM".into(), "M".into())])
        };
        let mut app = mega();
        named(&mut app);
        sends(&mut app, 1.0, "USART1");
        sends(&mut app, 2.0, "USART0");
        app.clear_serial("M");
        assert_eq!(line(&app), "USART0");
        assert_eq!(app.serial_output_on("M", "USART0"), "");
        assert_eq!(app.serial_output_on("M", "USART1"), "h");
        // A baud set for the line shown, before another sends.
        let mut app = mega();
        named(&mut app);
        sends(&mut app, 1.0, "USART1");
        assert!(app.set_serial_baud("M", 38400));
        sends(&mut app, 2.0, "USART0");
        assert_eq!(line(&app), "USART1");
        assert_eq!(app.serial_monitors()[0].settings.baud, 38400);
    }
}
