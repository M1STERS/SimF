//! The Serial monitor's pure parts: what each chip sent over USART0 and when (read from
//! a run's events), its lines and the combined log, the views, the lamps, a micro
//! part's monitor settings, and the serial lines a live run adds to the netlist (a
//! board's USB chip's, a bare chip's adapter on a free receive pin).

use std::collections::{BTreeMap, HashSet};

use simf_components::InstrumentKind;
use simf_core::Event;
use simf_schematic::{
    Catalog, Generated, ItemId, LineSource, Net, Part, PartKind, PinRef, Schematic, SymbolPin,
};

/// What follows a line typed into the monitor: the choices of Arduino's Serial Monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ending {
    /// Nothing.
    None,
    /// `\n`.
    #[default]
    Newline,
    /// `\r\n`.
    Both,
}

impl Ending {
    /// Every choice, in the order the monitor lists them.
    pub const ALL: [Ending; 3] = [Ending::None, Ending::Newline, Ending::Both];

    /// The bytes it adds.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Ending::None => b"",
            Ending::Newline => b"\n",
            Ending::Both => b"\r\n",
        }
    }

    /// Its name in the monitor.
    pub fn label(self) -> &'static str {
        match self {
            Ending::None => "No line ending",
            Ending::Newline => "Newline",
            Ending::Both => "Both NL & CR",
        }
    }
}

/// The bytes of a typed line: its text, then its ending.
pub fn line_bytes(text: &str, ending: Ending) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.extend_from_slice(ending.bytes());
    bytes
}

/// The baud rates the monitor offers (Arduino's Serial Monitor's common ones).
pub const BAUDS: [u32; 9] = [300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200];

/// The baud rate a serial line starts at, `Serial.begin(9600)`'s.
pub const DEFAULT_BAUD: u32 = 9600;

/// What the chips of a run did over USART0, by part (the name before the first `:` of
/// the event, `X1` of `X1:chip USART0 sent 0x68 'h'`), in the order they first did:
/// each byte a chip sent and when, when it last received one, and what was typed into
/// it (for Echo). A part is kept under the name the window shows ([`Terminal::name_parts`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Terminal {
    ports: Vec<Port>,
    /// Each part's netlist name and the name the window shows (`XUno1`, `Uno1`).
    names: Vec<(String, String)>,
}

/// One part's USART0, as the monitor keeps it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Port {
    part: String,
    /// The bytes the chip sent, the newest [`TERMINAL_BYTES`].
    sent: Vec<u8>,
    /// When each of `sent` was sent (the run's time, in seconds).
    times: Vec<f64>,
    /// When the chip last received a byte.
    received: Option<f64>,
    /// The lines typed into it, each with the run's time it was sent at.
    typed: Vec<(f64, Vec<u8>)>,
}

/// The most bytes the monitor keeps of one part: the newest (a sketch that prints in a
/// loop sends kilobytes a second, and goes on as long as the run does). What was typed
/// into a part is kept to as many bytes.
pub const TERMINAL_BYTES: usize = 64 * 1024;

/// How long a monitor's RX or TX lamp stays lit after a byte, in the run's seconds.
pub const LAMP_SECONDS: f64 = 0.1;

/// A line of a monitor: its bytes, with the `\n` that ends it (none while it is still
/// being received, or when a typed line ended it), and the run's time of its first
/// byte.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line<'a> {
    /// The run's time of its first byte (of a typed line: when it was sent).
    pub time: f64,
    /// Its bytes.
    pub bytes: &'a [u8],
    /// Whether it was typed into the chip (shown with Echo), not sent by it.
    pub typed: bool,
}

/// How a monitor shows bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    /// As text: see [`shown`].
    #[default]
    Text,
    /// Two hex digits a byte, spaced: `68 69 0D 0A`.
    Hex,
}

impl View {
    /// Both views, in the order a monitor lists them.
    pub const ALL: [View; 2] = [View::Text, View::Hex];

    /// Its name on its key.
    pub fn label(self) -> &'static str {
        match self {
            View::Text => "Text",
            View::Hex => "Hex",
        }
    }

    /// A line's bytes as this view shows them, on one row: text without the `\n` that
    /// ends the line, or hex with it.
    pub fn render(self, bytes: &[u8]) -> String {
        match self {
            View::Text => {
                let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
                shown(body)
            }
            View::Hex => hex(bytes),
        }
    }

    /// A line's bytes as this view shows them, on rows of at most [`HEX_ROW_BYTES`] or
    /// [`TEXT_ROW_BYTES`] bytes each (one row for a line that fits): a sketch that sends
    /// bytes with no `\n` makes a line of up to 64 KiB, which a screen lays out only a
    /// row at a time.
    pub fn rows(self, bytes: &[u8]) -> Vec<String> {
        let (body, per) = match self {
            View::Text => (bytes.strip_suffix(b"\n").unwrap_or(bytes), TEXT_ROW_BYTES),
            View::Hex => (bytes, HEX_ROW_BYTES),
        };
        if body.is_empty() {
            return vec![String::new()];
        }
        body.chunks(per)
            .map(|chunk| match self {
                View::Text => shown(chunk),
                View::Hex => hex(chunk),
            })
            .collect()
    }
}

/// The most bytes of a line on one row in Hex: a hex dump's sixteen.
pub const HEX_ROW_BYTES: usize = 16;

/// The most bytes of a line on one row in Text.
pub const TEXT_ROW_BYTES: usize = 256;

/// Bytes as two hex digits each, spaced: `68 69 0D 0A`.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut text = String::with_capacity(bytes.len() * 3);
    for (k, &b) in bytes.iter().enumerate() {
        if k > 0 {
            text.push(' ');
        }
        text.push(char::from(DIGITS[usize::from(b >> 4)]));
        text.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    text
}

/// The time stamp of a line in the combined log: the run's time in milliseconds, to the
/// microsecond (`12.304 ms`).
pub fn stamp(time: f64) -> String {
    format!("{:.3} ms", time * 1e3)
}

/// Whether a lamp is lit at the run's time `now`, its last byte at `last`: for
/// [`LAMP_SECONDS`] from that byte on.
pub fn lamp(last: Option<f64>, now: f64) -> bool {
    last.is_some_and(|t| now >= t && now - t < LAMP_SECONDS)
}

impl Terminal {
    /// Takes the bytes sent, and the times of those received, in `events`.
    pub fn feed(&mut self, events: &[Event]) {
        for event in events {
            if let Some((who, data)) = simf_avr::usart_sent(&event.what) {
                let port = self.port_mut(who);
                // A 9-bit frame's ninth bit is not a byte's: the monitor shows the low eight.
                port.sent.push((data & 0xff) as u8);
                port.times.push(event.time);
            } else if let Some((who, _)) = simf_avr::usart_received(&event.what) {
                self.port_mut(who).received = Some(event.time);
            }
        }
        for port in &mut self.ports {
            if port.sent.len() > TERMINAL_BYTES {
                let over = port.sent.len() - TERMINAL_BYTES;
                port.sent.drain(..over);
                port.times.drain(..over);
            }
        }
    }

    /// Keeps `bytes`, typed into `part` at the run's time `time`, for Echo.
    pub fn typed(&mut self, part: &str, time: f64, bytes: &[u8]) {
        let port = self.port_mut(part);
        port.typed.push((time, bytes.to_vec()));
        let mut kept: usize = port.typed.iter().map(|(_, b)| b.len()).sum();
        let mut over = 0;
        while kept > TERMINAL_BYTES && over + 1 < port.typed.len() {
            kept -= port.typed[over].1.len();
            over += 1;
        }
        port.typed.drain(..over);
    }

    /// Keeps the bytes of the part whose netlist name is the first of a pair under the
    /// second, the name the window shows (`XUno1` → `Uno1`), from the next bytes on. A
    /// part not named keeps its netlist name (a netlist open as text).
    pub fn name_parts(&mut self, names: Vec<(String, String)>) {
        self.names = names;
    }

    /// The port of `who` (`X1:chip` or `X1`), added if it is new.
    fn port_mut(&mut self, who: &str) -> &mut Port {
        let part = who.split(':').next().unwrap_or(who);
        let part = self
            .names
            .iter()
            .find(|(netlist, _)| netlist.eq_ignore_ascii_case(part))
            .map_or(part, |(_, shown)| shown.as_str())
            .to_string();
        let part = part.as_str();
        let k = match self
            .ports
            .iter()
            .position(|p| p.part.eq_ignore_ascii_case(part))
        {
            Some(k) => k,
            None => {
                self.ports.push(Port {
                    part: part.to_string(),
                    ..Port::default()
                });
                self.ports.len() - 1
            }
        };
        &mut self.ports[k]
    }

    fn port(&self, part: &str) -> Option<&Port> {
        self.ports
            .iter()
            .find(|p| p.part.eq_ignore_ascii_case(part))
    }

    /// The parts that sent something, in the order they first did.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.ports
            .iter()
            .filter(|p| !p.sent.is_empty())
            .map(|p| p.part.as_str())
    }

    /// The bytes `part` sent (none if it sent none).
    pub fn bytes(&self, part: &str) -> &[u8] {
        self.port(part).map_or(&[], |p| p.sent.as_slice())
    }

    /// What `part` sent, as the monitor's text shows it: see [`shown`].
    pub fn text(&self, part: &str) -> String {
        shown(self.bytes(part))
    }

    /// The run's time of the last byte `part` sent: its TX lamp.
    pub fn last_sent(&self, part: &str) -> Option<f64> {
        self.port(part).and_then(|p| p.times.last().copied())
    }

    /// The run's time of the last byte `part` received, from whatever drives its RX
    /// pin: its RX lamp.
    pub fn last_received(&self, part: &str) -> Option<f64> {
        self.port(part).and_then(|p| p.received)
    }

    /// `part`'s lines in time order: what it sent, split after each `\n`, and with
    /// `echo` what was typed into it, a line for each send. A line's time is its first
    /// byte's (of the bytes kept); the line still being received is the last of those it
    /// sent. With `echo`, a typed line also ends the line the chip had begun before it
    /// (a prompt with no `\n`), so that what the chip sends after it shows below it.
    pub fn lines(&self, part: &str, echo: bool) -> Vec<Line<'_>> {
        let Some(port) = self.port(part) else {
            return Vec::new();
        };
        let typed: Vec<f64> = if echo {
            port.typed.iter().map(|(t, _)| *t).collect()
        } else {
            Vec::new()
        };
        let mut next_typed = 0;
        let mut lines = Vec::new();
        let mut start = 0;
        for (k, &b) in port.sent.iter().enumerate() {
            // A line typed before this byte, while a line was begun: that line ends.
            let mut typed_before = false;
            while next_typed < typed.len() && typed[next_typed] < port.times[k] {
                typed_before = true;
                next_typed += 1;
            }
            if typed_before && start < k {
                lines.push(Line {
                    time: port.times[start],
                    bytes: &port.sent[start..k],
                    typed: false,
                });
                start = k;
            }
            if b == b'\n' {
                lines.push(Line {
                    time: port.times[start],
                    bytes: &port.sent[start..=k],
                    typed: false,
                });
                start = k + 1;
            }
        }
        if start < port.sent.len() {
            lines.push(Line {
                time: port.times[start],
                bytes: &port.sent[start..],
                typed: false,
            });
        }
        if echo {
            lines.extend(port.typed.iter().map(|(time, bytes)| Line {
                time: *time,
                bytes,
                typed: true,
            }));
            // Stable: at one time, what was sent before what was typed.
            lines.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        lines
    }

    /// The combined log: the lines of each of `parts` (a part and whether its Echo is
    /// on), in time order; at one time, in the order of `parts`.
    pub fn merged<'a>(&'a self, parts: &[(&str, bool)]) -> Vec<(&'a str, Line<'a>)> {
        let mut all: Vec<(&str, Line<'_>)> = Vec::new();
        for &(part, echo) in parts {
            let Some(port) = self.port(part) else {
                continue;
            };
            all.extend(
                self.lines(part, echo)
                    .into_iter()
                    .map(|line| (port.part.as_str(), line)),
            );
        }
        all.sort_by(|a, b| a.1.time.total_cmp(&b.1.time));
        all
    }

    /// Forgets what `part` sent and what was typed into it (its Clear key).
    pub fn clear_part(&mut self, part: &str) {
        if let Some(port) = self
            .ports
            .iter_mut()
            .find(|p| p.part.eq_ignore_ascii_case(part))
        {
            port.sent.clear();
            port.times.clear();
            port.typed.clear();
        }
    }

    /// Forgets everything (a new run).
    pub fn clear(&mut self) {
        self.ports.clear();
    }
}

/// Bytes as the monitor's text shows them: printable ASCII as itself, `\n` and `\t` as they
/// are, `\r` dropped (so that `\r\n` is one line break), any other byte as `\xHH`.
pub fn shown(bytes: &[u8]) -> String {
    let mut text = String::new();
    for &b in bytes {
        match b {
            b'\r' => {}
            b'\n' | b'\t' | 0x20..=0x7e => text.push(char::from(b)),
            _ => text.push_str(&format!("\\x{b:02X}")),
        }
    }
    text
}

/// A micro part's Serial monitor settings, kept in the part's `settings` (outside the
/// netlist, with no undo step) under keys that start `serial.`: only those that differ
/// from the defaults are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorSettings {
    /// Text or Hex (`serial.view`: `text`, `hex`).
    pub view: View,
    /// Whether what is typed is shown (`serial.echo`: `true`, `false`); off by default,
    /// as in Arduino's Serial Monitor.
    pub echo: bool,
    /// What follows a typed line (`serial.ending`: `none`, `lf`, `crlf`).
    pub ending: Ending,
    /// The baud of the part's serial line (`serial.baud`, one of [`BAUDS`]), from the
    /// next live run on.
    pub baud: u32,
    /// Whether the part's pane is shown (`serial.shown`: `true`, `false`).
    pub shown: bool,
}

impl Default for MonitorSettings {
    fn default() -> Self {
        MonitorSettings {
            view: View::Text,
            echo: false,
            ending: Ending::Newline,
            baud: DEFAULT_BAUD,
            shown: true,
        }
    }
}

/// The start of the monitor's keys in a part's settings.
const PREFIX: &str = "serial.";

impl Ending {
    /// Its word in a part's settings.
    fn word(self) -> &'static str {
        match self {
            Ending::None => "none",
            Ending::Newline => "lf",
            Ending::Both => "crlf",
        }
    }
}

impl MonitorSettings {
    /// The settings in `map`, and what of them could not be read (each such setting
    /// keeps its default). Keys that do not start `serial.` are another tool's, and
    /// left alone.
    pub fn from_map(map: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        let mut s = MonitorSettings::default();
        let mut problems = Vec::new();
        for (key, value) in map {
            let Some(field) = key.strip_prefix(PREFIX) else {
                continue;
            };
            let v = value.trim();
            let flag = match v {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            let read = match field {
                "view" => View::ALL
                    .into_iter()
                    .find(|w| w.label().eq_ignore_ascii_case(v))
                    .map(|w| s.view = w)
                    .ok_or("`text` or `hex`".to_string()),
                "echo" => flag.map(|f| s.echo = f).ok_or("`true` or `false`".into()),
                "shown" => flag.map(|f| s.shown = f).ok_or("`true` or `false`".into()),
                "ending" => Ending::ALL
                    .into_iter()
                    .find(|e| e.word() == v)
                    .map(|e| s.ending = e)
                    .ok_or("`none`, `lf` or `crlf`".into()),
                "baud" => v
                    .parse::<u32>()
                    .ok()
                    .filter(|b| BAUDS.contains(b))
                    .map(|b| s.baud = b)
                    .ok_or_else(|| {
                        let bauds: Vec<String> = BAUDS.iter().map(u32::to_string).collect();
                        format!("one of {}", bauds.join(", "))
                    }),
                _ => {
                    problems.push(format!(
                        "`{key}` is not a Serial monitor setting (view, echo, ending, baud, shown)"
                    ));
                    continue;
                }
            };
            if let Err(expected) = read {
                problems.push(format!("`{key}` is `{v}`: it is {expected}"));
            }
        }
        (s, problems)
    }

    /// `map` with these settings in place of its `serial.` keys (the others kept).
    pub fn written(&self, map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut map: BTreeMap<String, String> = map
            .iter()
            .filter(|(k, _)| !k.starts_with(PREFIX))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let base = MonitorSettings::default();
        let mut put = |field: &str, value: String| {
            map.insert(format!("{PREFIX}{field}"), value);
        };
        if self.view != base.view {
            put("view", self.view.label().to_ascii_lowercase());
        }
        if self.echo != base.echo {
            put("echo", self.echo.to_string());
        }
        if self.ending != base.ending {
            put("ending", self.ending.word().into());
        }
        if self.baud != base.baud {
            put("baud", self.baud.to_string());
        }
        if self.shown != base.shown {
            put("shown", self.shown.to_string());
        }
        map
    }
}

/// A serial line a live run adds: the part, the `uart()` source that types into it, and
/// its baud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbLine {
    /// The part's name.
    pub part: String,
    /// The source's name (`VUSB_XUNO`).
    pub source: String,
    /// Its baud.
    pub baud: u32,
}

/// A part whose serial line a live run leaves out, its receive pin being wired to
/// something else: its monitor only listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listening {
    /// The part's name.
    pub part: String,
    /// Its receive pin, as its symbol labels it (`pd0`).
    pub pin: String,
    /// What else is on the pin's net: other parts' pins (`X2's pd1`), and `ground`.
    pub wired_to: Vec<String>,
}

impl Listening {
    /// Why its monitor only listens: `RX (pd0) is wired to X2's pd1: this monitor only
    /// listens`, naming two at most.
    pub fn reason(&self) -> String {
        let named = match self.wired_to.as_slice() {
            [] => "something else".to_string(),
            [one] => one.clone(),
            [one, two] => format!("{one} and {two}"),
            [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
        };
        format!(
            "RX ({}) is wired to {named}: this monitor only listens",
            self.pin
        )
    }
}

/// The serial lines a live run adds, and the parts left without one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbLines {
    /// The lines added, in the order of the parts.
    pub lines: Vec<UsbLine>,
    /// The parts whose line was left out (`only_if_free`, with the pin wired).
    pub listening: Vec<Listening>,
}

/// Whether the parts of a component only read the voltages of their pins (a voltmeter,
/// an oscilloscope), so that on a receive pin's net they leave it free.
fn only_reads(def: &simf_components::ComponentDef) -> bool {
    def.instrument.as_ref().is_some_and(|i| {
        matches!(
            i.kind,
            InstrumentKind::Voltmeter { .. } | InstrumentKind::Oscilloscope { .. }
        )
    })
}

/// Adds to `generated`, before its `.end`, the serial line of each part whose component
/// has one (`[serial]`): a `uart()` source with no text at the part's baud (`baud`),
/// behind the component's resistance to its pin, which the Serial monitor types into.
/// A line that is there only if its pin is free (`only_if_free`, a bare chip's adapter)
/// is left out when anything else is on the pin's net (another part's pin, or ground;
/// a voltmeter's or an oscilloscope's pins do not count, as they only read), and the
/// part is listed as only listening. The lines name the part as where they come from,
/// so that an error on them points at it. Names that the schematic uses already get a
/// number after them.
pub fn add_usb_lines(
    schematic: &Schematic,
    catalog: &Catalog,
    generated: &mut Generated,
    baud: impl Fn(&Part) -> u32,
) -> UsbLines {
    let mut taken: HashSet<String> = schematic
        .parts
        .iter()
        .flat_map(|p| {
            [
                p.name.to_ascii_lowercase(),
                p.netlist_name().to_ascii_lowercase(),
            ]
        })
        .chain(
            generated
                .connectivity
                .nets
                .iter()
                .map(|n| n.name.to_ascii_lowercase()),
        )
        .collect();
    let mut fresh = |base: String| {
        let mut name = base.clone();
        let mut k = 1;
        while !taken.insert(name.to_ascii_lowercase()) {
            name = format!("{base}_{k}");
            k += 1;
        }
        name
    };
    let mut added: Vec<(ItemId, String)> = Vec::new();
    let mut lines = Vec::new();
    let mut listening = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(component) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(component) else {
            continue;
        };
        let Some(serial) = &def.serial else {
            continue;
        };
        let Ok(pins) = catalog.pins(part) else {
            continue;
        };
        let Some(k) = pins
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&serial.pin))
        else {
            continue;
        };
        let Some(net) = generated.connectivity.pin_net((part.id, k)) else {
            continue;
        };
        if serial.only_if_free {
            let wired_to = wired_to(schematic, catalog, net, (part.id, k));
            if !wired_to.is_empty() {
                listening.push(Listening {
                    part: part.name.clone(),
                    pin: pin_label(&pins[k]),
                    wired_to,
                });
                continue;
            }
        }
        let net = net.name.clone();
        let baud = baud(part);
        let source = fresh(format!("VUSB_{}", part.name));
        let resistor = fresh(format!("RUSB_{}", part.name));
        let node = fresh(format!("usb_{}", part.name.to_ascii_lowercase()));
        added.push((
            part.id,
            format!(
                "* {}'s serial line (live runs only): the Serial monitor types into {} through {}",
                part.name, serial.pin, serial.r
            ),
        ));
        added.push((part.id, format!("{source} {node} 0 uart(\"\" baud={baud})")));
        added.push((part.id, format!("{resistor} {node} {net} {}", serial.r)));
        lines.push(UsbLine {
            part: part.name.clone(),
            source,
            baud,
        });
    }
    if added.is_empty() {
        return UsbLines { lines, listening };
    }
    // Before `.end`, the last line.
    let end = generated
        .lines
        .iter()
        .rposition(|s| *s == LineSource::End)
        .unwrap_or(generated.lines.len());
    let mut text: Vec<&str> = generated.text.lines().collect();
    let at = end.min(text.len());
    let new: Vec<String> = added.iter().map(|(_, l)| l.clone()).collect();
    text.splice(at..at, new.iter().map(String::as_str));
    let mut joined = text.join("\n");
    joined.push('\n');
    generated.text = joined;
    generated.lines.splice(
        end..end,
        added.iter().map(|(id, l)| {
            if l.starts_with('*') {
                LineSource::Comment
            } else {
                LineSource::Part(*id)
            }
        }),
    );
    UsbLines { lines, listening }
}

/// A pin's name as its symbol labels it.
fn pin_label(pin: &SymbolPin) -> String {
    if pin.label.is_empty() {
        pin.name.clone()
    } else {
        pin.label.clone()
    }
}

/// What else is on `net` than pin `own`: other parts' pins (`X2's pd1`), save those of
/// parts that only read, and `ground` for the ground net.
fn wired_to(schematic: &Schematic, catalog: &Catalog, net: &Net, own: PinRef) -> Vec<String> {
    let mut found = Vec::new();
    if net.name == "0" {
        found.push("ground".to_string());
    }
    for &(id, k) in &net.pins {
        if (id, k) == own {
            continue;
        }
        let Some(other) = schematic.parts.iter().find(|p| p.id == id) else {
            continue;
        };
        if let PartKind::Component(component) = &other.kind
            && catalog
                .component(component)
                .is_ok_and(|def| only_reads(&def))
        {
            continue;
        }
        let pin = catalog
            .pins(other)
            .ok()
            .and_then(|pins| pins.get(k).map(pin_label))
            .unwrap_or_else(|| format!("pin {}", k + 1));
        found.push(format!("{}'s {pin}", other.name));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(what: &str) -> Event {
        Event {
            time: 0.0,
            sweep: None,
            what: what.into(),
        }
    }

    fn at(time: f64, what: &str) -> Event {
        Event {
            time,
            sweep: None,
            what: what.into(),
        }
    }

    /// `text` sent by `part`, a byte every `step` seconds from `from`.
    fn sending(part: &str, from: f64, step: f64, text: &[u8]) -> Vec<Event> {
        text.iter()
            .enumerate()
            .map(|(k, b)| {
                at(
                    from + k as f64 * step,
                    &format!("{part}:chip USART0 sent 0x{b:02x}"),
                )
            })
            .collect()
    }

    fn texts(lines: &[Line<'_>]) -> Vec<(f64, String, bool)> {
        lines
            .iter()
            .map(|l| (l.time, View::Text.render(l.bytes), l.typed))
            .collect()
    }

    #[test]
    fn a_chip_s_bytes_are_kept_under_its_part_s_shown_name() {
        let mut terminal = Terminal::default();
        terminal.name_parts(vec![("XUno1".into(), "Uno1".into())]);
        terminal.feed(&sending("XUNO1", 1.0, 0.5, b"hi\n"));
        terminal.feed(&sending("XU2", 1.0, 0.5, b"yo\n"));
        assert_eq!(terminal.text("Uno1"), "hi\n");
        assert_eq!(
            terminal.text("XU2"),
            "yo\n",
            "a name not in the table is kept"
        );
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["Uno1", "XU2"]);
        // Clearing forgets the bytes, not the names.
        terminal.clear();
        terminal.feed(&sending("XUno1", 2.0, 0.5, b"a"));
        assert_eq!(terminal.text("uno1"), "a");
    }

    #[test]
    fn a_line_is_timed_by_its_first_byte_and_the_last_may_be_unfinished() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 0.5, b"ab\r\n\ncd"));
        let lines = terminal.lines("x1", false);
        assert_eq!(
            texts(&lines),
            [
                (1.0, "ab".to_string(), false),
                (3.0, String::new(), false),
                (3.5, "cd".to_string(), false),
            ]
        );
        assert_eq!(lines[0].bytes, b"ab\r\n");
        assert!(lines[1].bytes == b"\n");
        assert!(!lines[2].bytes.ends_with(b"\n"));
        // The line goes on where it stopped.
        terminal.feed(&sending("X1", 4.5, 0.5, b"e\n"));
        let lines = terminal.lines("X1", false);
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[2].time, lines[2].bytes), (3.5, &b"cde\n"[..]));
        assert!(terminal.lines("X9", true).is_empty());
        assert!(Terminal::default().lines("X1", true).is_empty());
    }

    #[test]
    fn echo_puts_each_typed_line_at_its_time() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 1.0, b"a\nb\n"));
        terminal.typed("X1", 2.5, b"hi\n");
        terminal.typed("X1", 3.0, b"yo");
        assert_eq!(
            texts(&terminal.lines("X1", true)),
            [
                (1.0, "a".to_string(), false),
                (2.5, "hi".to_string(), true),
                (3.0, "b".to_string(), false),
                (3.0, "yo".to_string(), true),
                // "yo" was typed while "b" was open: what came after it is a line.
                (4.0, String::new(), false),
            ]
        );
        assert_eq!(texts(&terminal.lines("X1", false)).len(), 2);
        // A part typed into that sent nothing still has its echo, and is not a part
        // that sent.
        terminal.typed("X2", 0.5, b"x\n");
        assert_eq!(
            texts(&terminal.lines("X2", true)),
            [(0.5, "x".to_string(), true)]
        );
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["X1"]);
    }

    #[test]
    fn a_typed_line_ends_the_line_the_chip_had_begun() {
        // The sketch asks "Name? " with no newline; "bob" is typed; it answers.
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 0.1, b"Name? "));
        terminal.typed("X1", 5.0, b"bob\n");
        terminal.feed(&sending("X1", 6.0, 0.1, b"Hi bob\n"));
        assert_eq!(
            texts(&terminal.lines("X1", true)),
            [
                (1.0, "Name? ".to_string(), false),
                (5.0, "bob".to_string(), true),
                (6.0, "Hi bob".to_string(), false),
            ]
        );
        // Without Echo, nothing typed shows: the chip's text is one line.
        assert_eq!(
            texts(&terminal.lines("X1", false)),
            [(1.0, "Name? Hi bob".to_string(), false)]
        );
        // A line typed between two lines the chip ended ends nothing; two typed lines
        // before one byte end its line once.
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 1.0, b"a\n"));
        terminal.typed("X1", 2.5, b"x\n");
        terminal.typed("X1", 2.6, b"y\n");
        terminal.feed(&sending("X1", 3.0, 1.0, b"b\n"));
        let lines = terminal.lines("X1", true);
        let sent: Vec<&[u8]> = lines.iter().filter(|l| !l.typed).map(|l| l.bytes).collect();
        assert_eq!(sent, [&b"a\n"[..], &b"b\n"[..]]);
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn the_combined_log_interleaves_the_parts_by_time() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 1.0, b"a\nb\n"));
        terminal.feed(&sending("X2", 1.5, 1.0, b"c\nd"));
        terminal.feed(&sending("X3", 0.0, 1.0, b"z\n"));
        terminal.typed("X2", 1.0, b"t\n");
        let merged: Vec<(&str, f64, String, bool)> = terminal
            .merged(&[("x2", true), ("X1", false), ("X9", true)])
            .into_iter()
            .map(|(p, l)| (p, l.time, View::Text.render(l.bytes), l.typed))
            .collect();
        assert_eq!(
            merged,
            [
                ("X2", 1.0, "t".to_string(), true),
                ("X1", 1.0, "a".to_string(), false),
                ("X2", 1.5, "c".to_string(), false),
                ("X1", 3.0, "b".to_string(), false),
                ("X2", 3.5, "d".to_string(), false),
            ]
        );
        assert!(terminal.merged(&[]).is_empty());
    }

    #[test]
    fn a_long_line_is_shown_on_rows_of_a_few_bytes() {
        assert_eq!(View::Text.rows(b"hi\n"), ["hi"]);
        assert_eq!(View::Text.rows(b"\n"), [""]);
        assert_eq!(View::Text.rows(b""), [""]);
        assert_eq!(View::Hex.rows(b"hi\n"), ["68 69 0A"]);
        let long: Vec<u8> = (0..40u8).collect();
        let rows = View::Hex.rows(&long);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], hex(&long[..16]));
        assert_eq!(rows[2], hex(&long[32..]));
        // The `\n` ending a line of exactly a row's bytes makes no empty row in Text.
        let mut text = vec![b'a'; TEXT_ROW_BYTES];
        text.push(b'\n');
        assert_eq!(View::Text.rows(&text), ["a".repeat(TEXT_ROW_BYTES)]);
        text.push(b'b');
        assert_eq!(View::Text.rows(&text[..TEXT_ROW_BYTES + 2]).len(), 2);
        assert_eq!(hex(&[0x00, 0x7f, 0xa5, 0xff]), "00 7F A5 FF");
    }

    #[test]
    fn hex_shows_every_byte_and_text_drops_the_line_end() {
        assert_eq!(hex(b"hi\r\n\xff"), "68 69 0D 0A FF");
        assert_eq!(hex(b""), "");
        assert_eq!(View::Hex.render(b"A\n"), "41 0A");
        assert_eq!(View::Text.render(b"A\r\n"), "A");
        assert_eq!(View::Text.render(b"A\n\n"), "A\n");
        assert_eq!(View::Text.render(b"\x01"), "\\x01");
        assert_eq!(View::default(), View::Text);
        assert_eq!(stamp(0.012_304), "12.304 ms");
        assert_eq!(stamp(0.0), "0.000 ms");
    }

    #[test]
    fn the_lamps_light_for_a_tenth_of_a_second_after_a_byte() {
        let mut terminal = Terminal::default();
        assert_eq!(terminal.last_sent("X1"), None);
        assert!(!lamp(None, 1.0));
        terminal.feed(&[
            at(1.0, "X1:chip USART0 sent 0x41 'A'"),
            at(1.2, "X1:chip USART0 received 0x42 'B' (frame error)"),
            at(1.3, "X1:chip USART0 received 0x43 'C'"),
            at(1.4, "X1:chip SPI master sent 0x12, received 0x34"),
        ]);
        assert_eq!(terminal.last_sent("x1"), Some(1.0));
        assert_eq!(terminal.last_received("X1"), Some(1.3));
        assert_eq!(terminal.bytes("X1"), b"A");
        let tx = terminal.last_sent("X1");
        assert!(lamp(tx, 1.0));
        assert!(lamp(tx, 1.0 + LAMP_SECONDS * 0.99));
        assert!(!lamp(tx, 1.0 + LAMP_SECONDS));
        // Exactly a lamp's time after its byte, it is out.
        assert!(lamp(Some(0.0), LAMP_SECONDS * 0.999));
        assert!(!lamp(Some(0.0), LAMP_SECONDS));
        assert!(!lamp(tx, 0.99));
        // Receiving only does not make a part one that sent.
        terminal.feed(&[at(2.0, "X2:chip USART0 received 0x41 'A'")]);
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["X1"]);
        assert_eq!(terminal.last_received("X2"), Some(2.0));
    }

    #[test]
    fn clear_forgets_one_part_and_the_times_go_with_the_bytes() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 0.0, 1.0, b"a\n"));
        terminal.feed(&sending("X2", 0.0, 1.0, b"b\n"));
        terminal.typed("X1", 0.5, b"t\n");
        terminal.clear_part("x1");
        assert!(terminal.lines("X1", true).is_empty());
        assert_eq!(terminal.lines("X2", false).len(), 1);
        // The newest bytes are kept with their own times.
        let mut terminal = Terminal::default();
        let first: Vec<Event> = (0..TERMINAL_BYTES)
            .map(|k| at(k as f64, "X1:chip USART0 sent 0x61 'a'"))
            .collect();
        terminal.feed(&first);
        terminal.feed(&sending("X1", 1e6, 1.0, b"\nb"));
        let lines = terminal.lines("X1", false);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time, 2.0);
        assert_eq!(lines[1].time, 1e6 + 1.0);
        // So is what was typed, a whole line at a time, the newest always.
        terminal.typed("X1", 0.0, &vec![b'x'; TERMINAL_BYTES]);
        terminal.typed("X1", 1.0, b"y");
        let typed: Vec<f64> = terminal
            .lines("X1", true)
            .iter()
            .filter(|l| l.typed)
            .map(|l| l.time)
            .collect();
        assert_eq!(typed, [1.0]);
        terminal.typed("X1", 2.0, &vec![b'z'; TERMINAL_BYTES + 1]);
        let typed = terminal
            .lines("X1", true)
            .into_iter()
            .filter(|l| l.typed)
            .count();
        assert_eq!(typed, 1);
    }

    #[test]
    fn monitor_settings_write_only_what_differs_and_read_back() {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let other = map(&[("a.on", "true")]);
        let default = MonitorSettings::default();
        assert_eq!(default.written(&other), other);
        assert_eq!(MonitorSettings::from_map(&other), (default, vec![]));
        let set = MonitorSettings {
            view: View::Hex,
            echo: true,
            ending: Ending::Both,
            baud: 115_200,
            shown: false,
        };
        let written = set.written(&other);
        assert_eq!(
            written,
            map(&[
                ("a.on", "true"),
                ("serial.baud", "115200"),
                ("serial.echo", "true"),
                ("serial.ending", "crlf"),
                ("serial.shown", "false"),
                ("serial.view", "hex"),
            ])
        );
        assert_eq!(MonitorSettings::from_map(&written), (set, vec![]));
        // Back to the defaults: the monitor's keys go, the others stay.
        assert_eq!(default.written(&written), other);
        for ending in Ending::ALL {
            let s = MonitorSettings { ending, ..default };
            assert_eq!(MonitorSettings::from_map(&s.written(&other)).0, s);
        }
    }

    #[test]
    fn monitor_settings_that_cannot_be_read_keep_their_defaults() {
        let map: BTreeMap<String, String> = [
            ("serial.baud", "250000"),
            ("serial.echo", "yes"),
            ("serial.ending", "\\n"),
            ("serial.view", "HEX"),
            ("serial.size", "3"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let (s, problems) = MonitorSettings::from_map(&map);
        assert_eq!(
            s,
            MonitorSettings {
                view: View::Hex,
                ..MonitorSettings::default()
            }
        );
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(
            problems[0].contains("`serial.baud` is `250000`"),
            "{}",
            problems[0]
        );
        assert!(problems[0].contains("115200"), "{}", problems[0]);
        assert!(problems[1].contains("`true` or `false`"), "{}", problems[1]);
        assert!(
            problems[2].contains("`none`, `lf` or `crlf`"),
            "{}",
            problems[2]
        );
        assert!(
            problems[3].contains("`serial.size` is not"),
            "{}",
            problems[3]
        );
    }

    #[test]
    fn a_listening_monitor_names_two_of_what_drives_its_rx_at_most() {
        let listening = |wired: &[&str]| Listening {
            part: "X1".into(),
            pin: "pd0".into(),
            wired_to: wired.iter().map(|w| w.to_string()).collect(),
        };
        let tail = ": this monitor only listens";
        for (wired, named) in [
            (&[][..], "something else"),
            (&["ground"][..], "ground"),
            (&["X2's pd1", "ground"][..], "X2's pd1 and ground"),
            (&["a", "b", "c"][..], "a, b and 1 more"),
            (&["a", "b", "c", "d"][..], "a, b and 2 more"),
        ] {
            assert_eq!(
                listening(wired).reason(),
                format!("RX (pd0) is wired to {named}{tail}")
            );
        }
    }

    #[test]
    fn the_terminal_keeps_what_each_part_sent() {
        let mut terminal = Terminal::default();
        terminal.feed(&[
            event("X1:chip USART0 received 0x41 'A'"),
            event("X1:chip USART0 sent 0x68 'h'"),
            event("X2:chip USART0 sent 0x41 'A'"),
            event("X1:chip SPI master sent 0x12, received 0x34"),
            event("X1:chip USART0 sent 0x0d '\\r'"),
            event("X1:chip USART0 sent 0x0a '\\n'"),
            event("X1:chip USART0 sent 0xff"),
            event("X3:chip USART0 sent 0x141"),
        ]);
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["X1", "X2", "X3"]);
        assert_eq!(terminal.bytes("x1"), b"h\r\n\xff");
        assert_eq!(terminal.text("X1"), "h\n\\xFF");
        assert_eq!(terminal.text("X2"), "A");
        assert_eq!(terminal.bytes("X3"), [0x41]);
        assert_eq!(terminal.text("X9"), "");
        terminal.clear();
        assert_eq!(terminal.parts().count(), 0);
    }

    #[test]
    fn the_terminal_keeps_the_newest_bytes_of_each_part() {
        let mut terminal = Terminal::default();
        let sent = |b: u8| event(&format!("X1:chip USART0 sent 0x{b:02x}"));
        let first: Vec<Event> = (0..TERMINAL_BYTES).map(|_| sent(b'a')).collect();
        terminal.feed(&first);
        terminal.feed(&[event("X2:chip USART0 sent 0x41 'A'")]);
        assert_eq!(terminal.bytes("X1").len(), TERMINAL_BYTES);
        terminal.feed(&[sent(b'b'), sent(b'c')]);
        let kept = terminal.bytes("X1");
        assert_eq!(kept.len(), TERMINAL_BYTES);
        assert_eq!(&kept[kept.len() - 3..], b"abc");
        assert_eq!(terminal.bytes("X2"), b"A");
    }

    #[test]
    fn a_line_is_its_text_and_its_ending() {
        assert_eq!(line_bytes("hi", Ending::None), b"hi");
        assert_eq!(line_bytes("hi", Ending::Newline), b"hi\n");
        assert_eq!(line_bytes("hi", Ending::Both), b"hi\r\n");
        assert_eq!(Ending::default(), Ending::Newline);
        assert_eq!(shown(b"a\tb\x01"), "a\tb\\x01");
    }
}
