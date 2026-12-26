//! The Serial monitor's pure parts: what each chip sent on each of its serial lines and
//! when (read from a run's events), its lines and the combined log, the views, the lamps, a micro
//! part's monitor settings, and the serial lines a live run adds to the netlist (a
//! board's USB chip's, a bare chip's adapter on a free receive pin).

use std::collections::{BTreeMap, HashSet};

use simf_components::{ComponentDef, InstrumentKind};
use simf_core::Event;
use simf_mcu::Framing;
use simf_schematic::{
    Catalog, Generated, ItemId, LineSource, Net, Part, PartKind, PinRef, Schematic, SymbolPin,
};

use super::listener::Listener;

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
pub const BAUDS: [u32; 15] = [
    300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 74880, 115_200, 230_400, 250_000, 500_000,
    1_000_000, 2_000_000,
];

/// The baud rate a serial line starts at, `Serial.begin(9600)`'s.
pub const DEFAULT_BAUD: u32 = 9600;

/// What the chips of a run did over their serial lines, by part (the name before the
/// first `:` of the event, `X1` of `X1:chip USART0 sent 0x68 'h'`), chip in it (the rest,
/// `chip`) and line (`USART0`, an ESP32-C3's `UART0`, `UART1`, `USB Serial/JTAG`), in the
/// order they first did: each byte a chip sent and when, when it last received one, and
/// what was typed into it (for Echo). A part is kept under the name the window shows
/// ([`Terminal::name_parts`]).
///
/// The methods take a line by its name alone (`USART0`: of a part of one chip, or of the
/// first chip of several to use it), or after its chip's (`helper:chip USART0`), as
/// [`ChipLine::tab`] has it.
///
/// The bytes are those a receiver at the monitor's baud reads on the chip's TX line
/// ([`Terminal::listen`]), which are the chip's own when the bauds agree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Terminal {
    ports: Vec<Port>,
    /// Each part's netlist name and the name the window shows (`XUno1`, `Uno1`).
    names: Vec<(String, String)>,
    /// The baud the monitor reads each line at: a part, its line's tab and the baud.
    bauds: Vec<(String, String, u32)>,
}

/// The ATmega328P's serial line, as its events name it.
pub const USART0: &str = "USART0";

/// One chip's serial line, as the monitor keeps it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Port {
    part: String,
    /// The chip's path inside the part; empty while it is not known (typed into before
    /// it did anything).
    chip: String,
    line: String,
    /// The bytes read from the chip, the newest [`TERMINAL_BYTES`].
    sent: Vec<u8>,
    /// When each of `sent` was sent (the run's time, in seconds).
    times: Vec<f64>,
    /// When the chip last sent a byte, read right or not.
    last_sent: Option<f64>,
    /// How the chip sends its frames, once it has said so.
    framing: Option<Framing>,
    listener: Listener,
    /// When the chip last received a byte.
    received: Option<f64>,
    /// The GPIO the program receives on, once an ESP32-C3's UART1 has said so.
    receives_on: Option<u8>,
    /// The lines typed into it, each with the run's time it was sent at.
    typed: Vec<(f64, Vec<u8>)>,
}

impl Port {
    /// Keeps the bytes `read`, each with its time.
    fn take(&mut self, read: Vec<(u8, f64)>) {
        for (byte, time) in read {
            self.sent.push(byte);
            self.times.push(time);
        }
    }

    /// Whether it is `part`'s `line`, by its name alone or after its chip's (names in any
    /// case).
    fn is(&self, part: &str, line: &str) -> bool {
        self.part.eq_ignore_ascii_case(part)
            && (self.line.eq_ignore_ascii_case(line)
                || tab_of(&self.chip, &self.line).eq_ignore_ascii_case(line))
    }
}

/// The name of the line `line` of the chip `chip` of a part of several.
fn tab_of(chip: &str, line: &str) -> String {
    format!("{chip} {line}")
}

/// A serial line of a part's chip, as the monitor shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipLine {
    /// The part of its settings' keys: `serial.uart0.view`; empty for an ATmega328P,
    /// whose keys are `serial.view`. In a part of several chips, the first's keys are
    /// those of a part of one, and another's start with its path:
    /// `serial.helper:chip:usart0.view`.
    pub key: String,
    /// The chip's path inside the part (`chip`, `c3:chip`).
    pub chip: String,
    /// Its name in the chip's events (`UART0`).
    pub line: String,
    /// Its name on its tab: as in the chip's events (`UART0`), after the chip's path in
    /// a part of several (`helper:chip USART0`).
    pub tab: String,
    /// Whether its receive pin is a setting ([`MonitorSettings::rx`]): an ESP32-C3's
    /// UART1's.
    pub any_pin: bool,
}

/// The lines of a chip of the model `model`, each with the word of its settings' keys
/// and its name: an ESP32-C3's USB Serial/JTAG, UART0 and UART1; an ESP32's three UARTs; an ATmega2560's four
/// USARTs; any other's USART0, the ATmega328P's.
fn model_lines(model: &str) -> Vec<(&'static str, &'static str)> {
    if model.eq_ignore_ascii_case("esp32c3") {
        LINE_KEYS
            .into_iter()
            .zip(simf_esp32c3::SERIAL_LINES)
            .collect()
    } else if model.eq_ignore_ascii_case("esp32") {
        ESP32_KEYS
            .into_iter()
            .zip(simf_esp32::SERIAL_LINES)
            .collect()
    } else if model.eq_ignore_ascii_case("atmega2560") {
        USART_KEYS.into_iter().zip(USARTS).collect()
    } else {
        vec![("", USART0)]
    }
}

/// The serial lines of the chips of the component `def`, the chip its `[serial]` types
/// into first, then in the file's order. None if it holds no chip.
pub fn chip_lines(def: &ComponentDef) -> Vec<ChipLine> {
    let mut mcus = def.mcus();
    if let Some(typed) = typed_chip(def) {
        // Stable: the others keep their order.
        mcus.sort_by_key(|(path, _)| *path != typed);
    }
    let several = mcus.len() > 1;
    let mut lines = Vec::new();
    for (k, (path, model)) in mcus.iter().enumerate() {
        for (key, line) in model_lines(model) {
            lines.push(ChipLine {
                any_pin: model.eq_ignore_ascii_case("esp32c3")
                    && line == simf_esp32c3::SERIAL_LINES[2],
                chip: path.clone(),
                line: line.to_string(),
                key: if k == 0 {
                    key.to_string()
                } else {
                    let word = if key.is_empty() { "usart0" } else { key };
                    format!("{path}:{word}")
                },
                tab: if several {
                    tab_of(path, line)
                } else {
                    line.to_string()
                },
            });
        }
    }
    lines
}

/// The GPIOs of the ESP32-C3 at `chip` (a path) that are on pins of `def`'s parts, each
/// with its pin's name, in order: those UART1 can be typed into on. Not GPIO12–17, the
/// flash's.
pub fn chip_gpios(def: &ComponentDef, chip: &str) -> Vec<(u8, String)> {
    let mut found: Vec<(u8, String)> = Vec::new();
    for pin in &def.pins {
        for on in def.mcu_pins(pin) {
            let gpio = gpio_of(&on.pin).filter(|n| !(12..=17).contains(n));
            if let Some(n) = gpio.filter(|_| on.path == chip)
                && !found.iter().any(|(m, _)| *m == n)
            {
                found.push((n, pin.clone()));
            }
        }
    }
    found.sort();
    found
}

/// The number of the ESP32-C3's pin `pin` (`gpio5`, in any case).
fn gpio_of(pin: &str) -> Option<u8> {
    let n: u8 = pin
        .to_ascii_lowercase()
        .strip_prefix("gpio")?
        .parse()
        .ok()?;
    (usize::from(n) < simf_esp32c3::GPIOS).then_some(n)
}

/// Whether `line` is an ESP32-C3's UART1, which has no pin of its own.
pub fn is_uart1(line: &ChipLine) -> bool {
    line.any_pin
}

/// The path of the chip `def`'s `[serial]` types into: of those that have its `channel`,
/// the one whose receive pin (an ATmega328P's PD0, an ATmega2560's PE0, an ESP32-C3's
/// GPIO20, an ESP32's GPIO3) is on its pin; else an ESP32-C3 with any GPIO there (its lines can be on any);
/// else the first.
fn typed_chip(def: &ComponentDef) -> Option<String> {
    let serial = def.serial.as_ref()?;
    let has = |model: &str| {
        model_lines(model)
            .iter()
            .any(|(_, l)| l.eq_ignore_ascii_case(&serial.channel))
    };
    let pins = def.mcu_pins(&serial.pin);
    let receives = |model: &str, pin: &str| {
        let own = match model.to_ascii_lowercase().as_str() {
            "atmega2560" => "pe0",
            "esp32c3" => "gpio20",
            "esp32" => "gpio3",
            _ => "pd0",
        };
        own.eq_ignore_ascii_case(pin)
    };
    // Not any pin: `mcu_pins` may give one that the model has not.
    let gpio = |pin: &str| {
        let pin = pin.to_ascii_lowercase();
        pin.strip_prefix("gpio")
            .is_some_and(|n| n.parse::<u8>().is_ok())
    };
    pins.iter()
        .filter(|p| has(&p.model) && receives(&p.model, &p.pin))
        .chain(pins.iter().filter(|p| has(&p.model) && gpio(&p.pin)))
        .map(|p| p.path.clone())
        .next()
        .or_else(|| {
            let mcus = def.mcus();
            mcus.into_iter().find(|(_, m)| has(m)).map(|(p, _)| p)
        })
}

/// The line of `lines`, `def`'s, that its `[serial]` types into.
pub fn typed_line<'a>(def: &ComponentDef, lines: &'a [ChipLine]) -> Option<&'a ChipLine> {
    let channel = &def.serial.as_ref()?.channel;
    // Its chip's lines are first.
    lines.iter().find(|l| {
        l.tab.eq_ignore_ascii_case(channel)
            || typed_chip(def).is_some_and(|c| l.tab.eq_ignore_ascii_case(&tab_of(&c, channel)))
    })
}

/// The most bytes the monitor keeps of one part: the newest (a sketch that prints in a
/// loop sends kilobytes a second, and goes on as long as the run does). What was typed
/// into a part is kept to as many bytes.
pub const TERMINAL_BYTES: usize = 64 * 1024;

/// Whether the line `tab` ([`ChipLine::tab`]) has a baud: every one but an ESP32-C3's USB
/// Serial/JTAG, which sends its bytes over USB.
pub fn has_baud(tab: &str) -> bool {
    !tab.ends_with(simf_esp32c3::SERIAL_LINES[0])
}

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
    /// Takes the bytes sent, and the times of those received, in `events`: an
    /// AVR's USARTs, an ESP32's UARTs, an ESP32-C3's UART0, UART1 and USB Serial/JTAG.
    pub fn feed(&mut self, events: &[Event]) {
        for event in events {
            let what = event.what.as_str();
            let sent = |unit| Some((unit, simf_avr::usart_sent_by(what, unit)?));
            let received = |unit| Some((unit, simf_avr::usart_received_by(what, unit)?));
            if let Some((unit, (who, data))) = USARTS.into_iter().find_map(sent) {
                // Its event is at the frame's end.
                self.sent(who, unit, data, event.time, true);
            } else if let Some((unit, (who, _))) = USARTS.into_iter().find_map(received) {
                self.port_mut(who, unit).received = Some(event.time);
            } else if let Some(e) = simf_esp32c3::serial_event(&event.what)
                .or_else(|| simf_esp32::serial_event(&event.what))
            {
                if e.sent {
                    // Its event is at the frame's start.
                    self.sent(e.who, e.line, u16::from(e.byte), event.time, false);
                } else {
                    self.port_mut(e.who, e.line).received = Some(event.time);
                }
            } else if let Some((who, line, framing)) = Framing::read(&event.what, &LINES) {
                self.port_mut(who, line).framing = Some(framing);
            } else if let Some((who, pad)) = simf_esp32c3::uart1_receives(&event.what) {
                self.port_mut(who, simf_esp32c3::SERIAL_LINES[2])
                    .receives_on = pad.and_then(|p| u8::try_from(p).ok());
            }
        }
        self.trim();
    }

    /// The bauds the monitor reads the lines at from the next bytes on: a part's name, a
    /// line of its chips' and its baud. A line not named, and one with no baud (an
    /// ESP32-C3's USB Serial/JTAG), gives its bytes as the chip sent them.
    pub fn listen(&mut self, bauds: Vec<(String, String, u32)>) {
        self.bauds = bauds;
    }

    /// The baud the monitor reads `port` at.
    fn baud_of(&self, port: &Port) -> Option<f64> {
        self.bauds
            .iter()
            .find(|(part, line, _)| port.is(part, line))
            .map(|&(.., baud)| f64::from(baud))
    }

    /// `who`'s `line` sent `data`, its event at `time`, the frame's end or its start.
    fn sent(&mut self, who: &str, line: &str, data: u16, time: f64, at_end: bool) {
        let k = self.port_index(who, line);
        let baud = self.baud_of(&self.ports[k]);
        let port = &mut self.ports[k];
        port.last_sent = Some(time);
        let mut read = Vec::new();
        match (port.framing, baud) {
            (Some(framing), Some(baud)) => {
                let start = if at_end {
                    time - framing.bits() / framing.baud
                } else {
                    time
                };
                port.listener
                    .frame((start, time), data, &framing, baud, &mut read);
            }
            // A 9-bit frame's ninth bit is not a byte's: the monitor shows the low eight.
            _ => read.push(((data & 0xff) as u8, time)),
        }
        port.take(read);
    }

    /// The run has come to `now` (infinite: it has ended), and [`Terminal::feed`] has its
    /// events up to there: the monitor reads the lines on, idle since their last frames.
    pub fn settle(&mut self, now: f64) {
        for k in 0..self.ports.len() {
            let Some(baud) = self.baud_of(&self.ports[k]) else {
                continue;
            };
            let port = &mut self.ports[k];
            let Some(framing) = port.framing else {
                continue;
            };
            // A frame that ends after `now` may not have its event yet.
            let known = now - framing.bits() / framing.baud;
            let mut read = Vec::new();
            port.listener.settle(known, baud, &mut read);
            port.take(read);
        }
        self.trim();
    }

    /// Keeps the newest [`TERMINAL_BYTES`] of each line.
    fn trim(&mut self) {
        for port in &mut self.ports {
            if port.sent.len() > TERMINAL_BYTES {
                let over = port.sent.len() - TERMINAL_BYTES;
                port.sent.drain(..over);
                port.times.drain(..over);
            }
        }
    }

    /// Keeps `bytes`, typed into `part`'s `line` at the run's time `time`, for Echo.
    pub fn typed(&mut self, part: &str, line: &str, time: f64, bytes: &[u8]) {
        let k = match self.ports.iter().position(|p| p.is(part, line)) {
            Some(k) => k,
            None => {
                // A chip's path has no space; a line's name may (`USB Serial/JTAG`).
                let (chip, line) = line
                    .split_once(' ')
                    .filter(|_| !is_line(line))
                    .unwrap_or(("", line));
                self.ports.push(Port {
                    part: part.to_string(),
                    chip: chip.to_string(),
                    line: line.to_string(),
                    ..Port::default()
                });
                self.ports.len() - 1
            }
        };
        let port = &mut self.ports[k];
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

    /// The port of `who` (`X1:chip` or `X1`) on `line`, added if it is new.
    fn port_mut(&mut self, who: &str, line: &str) -> &mut Port {
        let k = self.port_index(who, line);
        &mut self.ports[k]
    }

    /// The index of [`Terminal::port_mut`].
    fn port_index(&mut self, who: &str, line: &str) -> usize {
        let (part, chip) = who.split_once(':').unwrap_or((who, ""));
        let part = self
            .names
            .iter()
            .find(|(netlist, _)| netlist.eq_ignore_ascii_case(part))
            .map_or(part, |(_, shown)| shown.as_str())
            .to_string();
        let same = |p: &Port| {
            p.part.eq_ignore_ascii_case(&part)
                && p.line.eq_ignore_ascii_case(line)
                && (p.chip.is_empty() || p.chip.eq_ignore_ascii_case(chip))
        };
        match self.ports.iter().position(same) {
            Some(k) => {
                self.ports[k].chip = chip.to_string();
                k
            }
            None => {
                self.ports.push(Port {
                    part,
                    chip: chip.to_string(),
                    line: line.to_string(),
                    ..Port::default()
                });
                self.ports.len() - 1
            }
        }
    }

    fn port(&self, part: &str, line: &str) -> Option<&Port> {
        self.ports.iter().find(|p| p.is(part, line))
    }

    /// The lines that sent something, each with its part and its chip's path in it, in
    /// the order they first did.
    pub fn ports(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.ports
            .iter()
            .filter(|p| p.last_sent.is_some())
            .map(|p| (p.part.as_str(), p.chip.as_str(), p.line.as_str()))
    }

    /// The first of `part`'s `lines` to have sent something.
    pub fn first_sent<'a>(&self, part: &str, lines: &'a [ChipLine]) -> Option<&'a ChipLine> {
        self.ports
            .iter()
            .filter(|p| p.last_sent.is_some())
            .find_map(|p| lines.iter().find(|l| p.is(part, &l.tab)))
    }

    /// The parts that sent something, each once, in the order they first did.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        let mut seen: Vec<&str> = Vec::new();
        for (part, ..) in self.ports() {
            if !seen.iter().any(|s| s.eq_ignore_ascii_case(part)) {
                seen.push(part);
            }
        }
        seen.into_iter()
    }

    /// The bytes read from `part`'s `line` (none if it sent none).
    pub fn bytes(&self, part: &str, line: &str) -> &[u8] {
        self.port(part, line).map_or(&[], |p| p.sent.as_slice())
    }

    /// What `part` sent on `line`, as the monitor's text shows it: see [`shown`].
    pub fn text(&self, part: &str, line: &str) -> String {
        shown(self.bytes(part, line))
    }

    /// The run's time of the last byte `part` sent on `line`: its TX lamp.
    pub fn last_sent(&self, part: &str, line: &str) -> Option<f64> {
        self.port(part, line).and_then(|p| p.last_sent)
    }

    /// The run's time of the last byte `part` received on `line`, from whatever drives
    /// its RX: its RX lamp.
    pub fn last_received(&self, part: &str, line: &str) -> Option<f64> {
        self.port(part, line).and_then(|p| p.received)
    }

    /// The GPIO `part`'s program receives on with `line`, an ESP32-C3's UART1, once it has
    /// set it up.
    pub fn receives_on(&self, part: &str, line: &str) -> Option<u8> {
        self.port(part, line).and_then(|p| p.receives_on)
    }

    /// `part`'s lines of text on `line` in time order: what it sent, split after each
    /// `\n`, and with `echo` what was typed into it, a line for each send. A line's time
    /// is its first byte's (of the bytes kept); the line still being received is the
    /// last of those it sent. With `echo`, a typed line also ends the line the chip had
    /// begun before it (a prompt with no `\n`), so that what the chip sends after it
    /// shows below it.
    pub fn lines(&self, part: &str, line: &str, echo: bool) -> Vec<Line<'_>> {
        let Some(port) = self.port(part, line) else {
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

    /// The combined log: the lines of text of each of `lines` (a part, its serial line
    /// and whether its Echo is on), in time order; at one time, in the order of `lines`.
    /// Each comes with its part as kept, and its serial line as `lines` has it.
    pub fn merged<'a>(
        &'a self,
        lines: &[(&str, &'a str, bool)],
    ) -> Vec<(&'a str, &'a str, Line<'a>)> {
        let mut all: Vec<(&str, &str, Line<'_>)> = Vec::new();
        for &(part, line, echo) in lines {
            let Some(port) = self.port(part, line) else {
                continue;
            };
            all.extend(
                self.lines(part, line, echo)
                    .into_iter()
                    .map(|l| (port.part.as_str(), line, l)),
            );
        }
        all.sort_by(|a, b| a.2.time.total_cmp(&b.2.time));
        all
    }

    /// Forgets what `part` sent on `line` and what was typed into it (its Clear key).
    pub fn clear_part(&mut self, part: &str, line: &str) {
        if let Some(port) = self.ports.iter_mut().find(|p| p.is(part, line)) {
            port.sent.clear();
            port.times.clear();
            port.last_sent = None;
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
    /// The GPIO an ESP32-C3's UART1 is typed into on (`serial.uart1.rx`: `gpio5`), from the
    /// next live run on; none at first. Of no other line.
    pub rx: Option<u8>,
}

impl Default for MonitorSettings {
    fn default() -> Self {
        MonitorSettings {
            view: View::Text,
            echo: false,
            ending: Ending::Newline,
            baud: DEFAULT_BAUD,
            shown: true,
            rx: None,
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

/// The keys of the lines of a chip of several (an ESP32-C3's): `serial.uart0.view`.
const LINE_KEYS: [&str; 3] = ["usb", "uart0", "uart1"];

/// The keys of an ESP32's lines.
const ESP32_KEYS: [&str; 3] = ["uart0", "uart1", "uart2"];

/// An ATmega2560's USARTs, and the keys of each: USART0's are those of a chip of one line
/// (`serial.view`), the others' have their own (`serial.usart1.view`).
const USARTS: [&str; 4] = [USART0, "USART1", "USART2", "USART3"];
const USART_KEYS: [&str; 4] = ["", "usart1", "usart2", "usart3"];

/// The names of the lines that say how they frame what they send.
const LINES: [&str; 7] = [
    USART0, "USART1", "USART2", "USART3", "UART0", "UART1", "UART2",
];

/// Whether `key` is the word of a line's settings, of any chip.
fn is_line_key(key: &str) -> bool {
    LINE_KEYS
        .iter()
        .chain(&ESP32_KEYS)
        .chain(&USART_KEYS[1..])
        .any(|k| k.eq_ignore_ascii_case(key))
}

/// Whether `name` is a chip's line's name alone, with no chip before it.
pub fn is_line(name: &str) -> bool {
    USARTS
        .iter()
        .chain(&simf_esp32c3::SERIAL_LINES)
        .chain(&simf_esp32::SERIAL_LINES)
        .any(|l| l.eq_ignore_ascii_case(name))
}

impl MonitorSettings {
    /// The defaults, with a line that starts at `baud` (its component's `[serial]`).
    pub fn default_at(baud: u32) -> Self {
        MonitorSettings {
            baud,
            ..MonitorSettings::default()
        }
    }

    /// The settings in `map` of a chip of one line (`serial.view` …), and what of them
    /// could not be read (each such setting keeps its default). Keys that do not start
    /// `serial.` are another tool's, and left alone; those of a chip's lines
    /// (`serial.uart0.view`) are read by [`MonitorSettings::of_line`].
    pub fn from_map(map: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        Self::of_line(map, "", DEFAULT_BAUD)
    }

    /// The settings in `map` of the line whose keys are `serial.<key>.…` (`key` empty:
    /// `serial.…`, a chip of one line), its baud `baud` unless set, and what of them
    /// could not be read. Whether the pane is shown (`serial.shown`) is the part's, for
    /// every line.
    pub fn of_line(map: &BTreeMap<String, String>, key: &str, baud: u32) -> (Self, Vec<String>) {
        let mut s = MonitorSettings::default_at(baud);
        let uart1 = key.rsplit(':').next() == Some(LINE_KEYS[2]);
        let mut problems = Vec::new();
        for (name, value) in map {
            let Some(field) = name.strip_prefix(PREFIX) else {
                continue;
            };
            let (line, field) = field.split_once('.').unwrap_or(("", field));
            let v = value.trim();
            let flag = match v {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            if line.is_empty() && field == "shown" {
                match flag {
                    Some(f) => s.shown = f,
                    // The part's: told once, with the part's own settings.
                    None if key.is_empty() => {
                        problems.push(format!("`{name}` is `{v}`: it is `true` or `false`"));
                    }
                    None => {}
                }
                continue;
            }
            if !line.eq_ignore_ascii_case(key) {
                // Another line's: its own reading tells of its mistakes. A key of no
                // line is told with the part's; one of a chip (`helper:chip:usart0`) that
                // the part has not, by [`unused_keys`].
                let known = line.contains(':') || is_line_key(line);
                if key.is_empty() && !known {
                    problems.push(format!(
                        "`{name}` is not a Serial monitor setting (view, echo, ending, baud, shown)"
                    ));
                }
                continue;
            }
            let read = match field {
                "view" => View::ALL
                    .into_iter()
                    .find(|w| w.label().eq_ignore_ascii_case(v))
                    .map(|w| s.view = w)
                    .ok_or("`text` or `hex`".to_string()),
                "echo" => flag.map(|f| s.echo = f).ok_or("`true` or `false`".into()),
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
                "rx" if uart1 => gpio_of(v)
                    .map(|n| s.rx = Some(n))
                    .ok_or("one of the chip's pins, such as `gpio5`".into()),
                _ => {
                    let fields = if key.is_empty() {
                        "view, echo, ending, baud, shown"
                    } else if uart1 {
                        "view, echo, ending, baud, rx"
                    } else {
                        "view, echo, ending, baud"
                    };
                    problems.push(format!(
                        "`{name}` is not a Serial monitor setting ({fields})"
                    ));
                    continue;
                }
            };
            if let Err(expected) = read {
                problems.push(format!("`{name}` is `{v}`: it is {expected}"));
            }
        }
        (s, problems)
    }

    /// `map` with these settings in place of its `serial.` keys of a chip of one line
    /// (the others kept).
    pub fn written(&self, map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        self.written_line(map, "", DEFAULT_BAUD)
    }

    /// `map` with these settings in place of the keys of the line `key` (see
    /// [`MonitorSettings::of_line`]) and of `serial.shown`, only those that differ from
    /// the defaults (`baud` the line's own); the others kept.
    pub fn written_line(
        &self,
        map: &BTreeMap<String, String>,
        key: &str,
        baud: u32,
    ) -> BTreeMap<String, String> {
        let own = |name: &str| -> bool {
            let Some(field) = name.strip_prefix(PREFIX) else {
                return false;
            };
            match field.split_once('.') {
                Some((line, _)) => !key.is_empty() && line.eq_ignore_ascii_case(key),
                None => key.is_empty() || field == "shown",
            }
        };
        let mut map: BTreeMap<String, String> = map
            .iter()
            .filter(|(k, _)| !own(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let base = MonitorSettings::default_at(baud);
        let prefix = if key.is_empty() {
            PREFIX.to_string()
        } else {
            format!("{PREFIX}{key}.")
        };
        let mut put = |field: &str, value: String| {
            map.insert(format!("{prefix}{field}"), value);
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
        if let Some(n) = self.rx {
            put("rx", format!("gpio{n}"));
        }
        if self.shown != base.shown {
            map.insert(format!("{PREFIX}shown"), self.shown.to_string());
        }
        map
    }
}

/// The settings in `map` that none of a part's `lines` reads, each in words: a one-line
/// chip's (`serial.baud`) on an ESP32-C3, whose lines each have their own, a line's
/// (`serial.uart0.view`) on a chip of one line, or one of a chip the part has not.
/// Unknown keys are [`MonitorSettings::from_map`]'s to name.
pub fn unused_keys(map: &BTreeMap<String, String>, lines: &[ChipLine]) -> Vec<String> {
    let many = !lines.iter().any(|l| l.key.is_empty());
    let read = |key: &str| lines.iter().any(|l| l.key.eq_ignore_ascii_case(key));
    let mut found = Vec::new();
    for name in map.keys() {
        let Some(field) = name.strip_prefix(PREFIX) else {
            continue;
        };
        match field.split_once('.') {
            None if many && field != "shown" => found.push(format!(
                "`{name}` is read by no line of this chip: each has its own \
                 (`serial.uart0.{field}`, `serial.{}.{field}`, …)",
                if read("usb") { "usb" } else { "uart1" }
            )),
            Some((line, _)) if line.contains(':') && !read(line) => {
                found.push(format!("`{name}` is of no line of this part's chips"));
            }
            Some((line, _)) if !many && lines.len() > 1 && is_line_key(line) && !read(line) => {
                found.push(format!("`{name}` is of no line of this part's chips"));
            }
            Some((line, field))
                if !many
                    && !read(line)
                    && LINE_KEYS
                        .iter()
                        .chain(&ESP32_KEYS)
                        .any(|k| k.eq_ignore_ascii_case(line)) =>
            {
                found.push(format!(
                    "`{name}` is a setting of an ESP32's lines: this chip has one line, set \
                     as `serial.{field}`"
                ));
            }
            _ => {}
        }
    }
    found
}

/// The monitor settings of the line part `part`'s `[serial]` types into (its baud
/// first): an ATmega328P's `serial.…`, an ESP32-C3's `serial.uart0.…`, starting at the
/// component's `baud`.
pub fn typed_settings(part: &Part, catalog: &Catalog) -> MonitorSettings {
    let def = match &part.kind {
        PartKind::Component(name) => catalog.component(name).ok(),
        _ => None,
    };
    let Some(serial) = def.as_ref().and_then(|d| d.serial.as_ref()) else {
        return MonitorSettings::from_map(&part.settings).0;
    };
    let lines = def.as_ref().map(|d| chip_lines(d)).unwrap_or_default();
    let key = def
        .as_ref()
        .and_then(|d| typed_line(d, &lines))
        .map_or("", |l| l.key.as_str());
    MonitorSettings::of_line(&part.settings, key, serial.baud).0
}
/// A serial line a live run adds: the part, the `uart()` source that types into it, and
/// its baud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbLine {
    /// The part's name.
    pub part: String,
    /// The chip's line it types into, as its tab is named ([`ChipLine::tab`]).
    pub line: String,
    /// The source's name (`VUSB_XUNO`).
    pub source: String,
    /// Its baud.
    pub baud: u32,
    /// The ESP32-C3s' GPIOs its pin is, each after its chip's path ([`ChipLine::chip`]).
    pub on: Vec<(String, u8)>,
}

/// A pin a monitor cannot type into, being wired to something else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listening {
    /// The part's name.
    pub part: String,
    /// Its pin, as its symbol labels it (`pd0`).
    pub pin: String,
    /// The ESP32-C3s' GPIOs it is, each after its chip's path ([`ChipLine::chip`]).
    pub on: Vec<(String, u8)>,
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
    /// The pins of ESP32-C3s that are wired: their UART1s cannot be typed into there.
    pub busy: Vec<Listening>,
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

/// A serial line a part asks for in a live run.
struct Wanted {
    /// The part's pin it goes to.
    pin: String,
    /// The resistance it goes through.
    r: String,
    only_if_free: bool,
    baud: u32,
    /// The line's tab ([`ChipLine::tab`]).
    line: String,
    /// Whether it is the component's own (`[serial]`), not a UART1's.
    own: bool,
    /// Its high level, in volts.
    v: String,
    /// What its comment calls it, and what its elements' names start with.
    what: &'static str,
    name: &'static str,
}

/// The ESP32-C3s' GPIOs that `def`'s pin `pin` is, each after its chip's path.
fn gpios_on(def: &ComponentDef, pin: &str) -> Vec<(String, u8)> {
    def.mcu_pins(pin)
        .iter()
        .filter_map(|p| Some((p.path.clone(), gpio_of(&p.pin)?)))
        .collect()
}

/// The serial lines part `part`, of the component `def`, asks for: its `[serial]`'s, at
/// `baud`; then each ESP32-C3's UART1's, on the pin its setting names.
fn wanted_lines(part: &Part, def: &ComponentDef, baud: u32) -> Vec<Wanted> {
    let chips = chip_lines(def);
    let mut wanted = Vec::new();
    if let Some(serial) = &def.serial {
        let typed = typed_line(def, &chips);
        wanted.push(Wanted {
            pin: serial.pin.clone(),
            r: serial.r.to_string(),
            only_if_free: serial.only_if_free,
            baud,
            line: typed.map_or_else(|| serial.channel.clone(), |l| l.tab.clone()),
            own: true,
            what: "serial line",
            name: "USB",
            v: serial.v.clone(),
        });
    }
    let base = def.serial.as_ref().map_or(DEFAULT_BAUD, |s| s.baud);
    for line in chips.iter().filter(|l| is_uart1(l)) {
        let settings = MonitorSettings::of_line(&part.settings, &line.key, base).0;
        let Some(gpio) = settings.rx else {
            continue;
        };
        let Some((_, pin)) = chip_gpios(def, &line.chip)
            .into_iter()
            .find(|(n, _)| *n == gpio)
        else {
            continue;
        };
        // Never two lines on one pin.
        if wanted.iter().any(|w| w.pin.eq_ignore_ascii_case(&pin)) {
            continue;
        }
        wanted.push(Wanted {
            pin,
            r: "1k".to_string(),
            only_if_free: true,
            baud: settings.baud,
            line: line.tab.clone(),
            own: false,
            what: "UART1 line",
            name: "RX1",
            v: "3.3".to_string(),
        });
    }
    wanted
}

/// Adds to `generated`, before its `.end`, the serial line of each part whose component
/// has one (`[serial]`): a `uart()` source with no text at the part's baud (`baud`),
/// behind the component's resistance to its pin, which the Serial monitor types into.
/// A line that is there only if its pin is free (`only_if_free`, a bare chip's adapter)
/// is left out when anything else is on the pin's net (another part's pin, or ground;
/// a voltmeter's or an oscilloscope's pins do not count, as they only read), and the
/// part is listed as only listening. An ESP32-C3's UART1 gets one too on the pin its
/// setting names ([`MonitorSettings::rx`]), as an adapter clipped onto it would: 1 kΩ at
/// 3.3 V, only if the pin is free, and none where the component's own line already is.
/// The lines name the part as where they come from,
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
    let mut busy: Vec<Listening> = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(component) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(component) else {
            continue;
        };
        let Ok(pins) = catalog.pins(part) else {
            continue;
        };
        // What else is on the net of the pin `name`, if it is one.
        let wiring = |name: &str| {
            let k = pins
                .iter()
                .position(|p| p.name.eq_ignore_ascii_case(name))?;
            let net = generated.connectivity.pin_net((part.id, k))?;
            let wired_to = wired_to(schematic, catalog, net, (part.id, k));
            let found = Listening {
                part: part.name.clone(),
                pin: pin_label(&pins[k]),
                on: gpios_on(&def, name),
                wired_to,
            };
            Some((net.name.clone(), found))
        };
        for line in chip_lines(&def).iter().filter(|l| is_uart1(l)) {
            for (_, pin) in chip_gpios(&def, &line.chip) {
                if let Some((_, l)) = wiring(&pin).filter(|(_, l)| !l.wired_to.is_empty()) {
                    busy.push(l);
                }
            }
        }
        for wanted in wanted_lines(part, &def, baud(part)) {
            let Some((net, found)) = wiring(&wanted.pin) else {
                continue;
            };
            if wanted.only_if_free && !found.wired_to.is_empty() {
                // UART1's is among the busy pins.
                if wanted.own {
                    listening.push(found);
                }
                continue;
            }
            let name = wanted.name;
            let source = fresh(format!("V{name}_{}", part.name));
            let resistor = fresh(format!("R{name}_{}", part.name));
            let node = fresh(format!("{name}_{}", part.name).to_ascii_lowercase());
            let (pin, r, baud) = (&wanted.pin, &wanted.r, wanted.baud);
            added.push((
                part.id,
                format!(
                    "* {}'s {} (live runs only): the Serial monitor types into {pin} through {r}",
                    part.name, wanted.what
                ),
            ));
            // 5 V is uart()'s own.
            let options = match wanted.v.as_str() {
                "5" => String::new(),
                v => format!(" v={v}"),
            };
            added.push((
                part.id,
                format!("{source} {node} 0 uart(\"\" baud={baud}{options})"),
            ));
            added.push((part.id, format!("{resistor} {node} {net} {r}")));
            lines.push(UsbLine {
                part: part.name.clone(),
                line: wanted.line,
                source,
                baud,
                on: found.on,
            });
        }
    }
    let all = UsbLines {
        lines,
        listening,
        busy,
    };
    if added.is_empty() {
        return all;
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
    all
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

    /// The serial lines of the shipped component `name`.
    fn of(name: &str) -> Vec<ChipLine> {
        let library = simf_components::Library::new(Vec::new());
        chip_lines(&library.load(name).unwrap().unwrap())
    }

    fn texts(lines: &[Line<'_>]) -> Vec<(f64, String, bool)> {
        lines
            .iter()
            .map(|l| (l.time, View::Text.render(l.bytes), l.typed))
            .collect()
    }

    /// `text` sent on `line` at 9600 baud, back to back from 1 ms: an ATmega's events are
    /// at its frames' ends, an ESP32-C3's at their starts.
    fn at_9600(line: &str, text: &[u8]) -> Vec<Event> {
        let frame = 10.0 / 9600.0;
        let first = if line == USART0 { 1e-3 + frame } else { 1e-3 };
        let mut events = vec![at(
            first,
            &format!("XU1:chip {line} sends at 9600 baud, 8N1"),
        )];
        events.extend(text.iter().enumerate().map(|(k, b)| {
            let time = first + k as f64 * frame;
            at(time, &format!("XU1:chip {line} sent 0x{b:02x}"))
        }));
        events
    }

    #[test]
    fn what_a_wrong_baud_reads_does_not_depend_on_when_the_window_looks() {
        for line in [USART0, "UART0"] {
            let events = at_9600(line, b"hello world");
            for baud in [4800, 19200, 115_200] {
                let listening = || {
                    let mut terminal = Terminal::default();
                    terminal.listen(vec![("XU1".into(), line.into(), baud)]);
                    terminal
                };
                // Then, after a pause, at 1200 baud.
                let mut events = events.clone();
                let frame = 10.0 / 1200.0;
                let first = if line == USART0 { 20e-3 + frame } else { 20e-3 };
                events.push(at(
                    first,
                    &format!("XU1:chip {line} sends at 1200 baud, 8N1"),
                ));
                events.extend((0..3).map(|k| {
                    let time = first + f64::from(k) * frame;
                    at(time, &format!("XU1:chip {line} sent 0x{:02x}", 0x35 + k))
                }));
                let mut whole = listening();
                whole.feed(&events);
                whole.settle(f64::INFINITY);
                let mut live = listening();
                let mut fed = 0;
                for k in 0..500 {
                    let now = f64::from(k) * 1e-4;
                    let due = events.iter().take_while(|e| e.time <= now).count();
                    live.feed(&events[fed..due]);
                    live.settle(now);
                    fed = due;
                }
                live.settle(f64::INFINITY);
                assert!(!whole.bytes("XU1", line).is_empty());
                assert_eq!(
                    (&whole.ports[0].sent, &whole.ports[0].times),
                    (&live.ports[0].sent, &live.ports[0].times),
                    "{line} at {baud}"
                );
            }
        }
    }

    #[test]
    fn a_byte_read_wrong_is_timed_inside_the_chips_frame() {
        // 0x00 is low for 9 bits: at twice the baud, a byte is read in half the frame.
        for line in [USART0, "UART0"] {
            let mut terminal = Terminal::default();
            terminal.listen(vec![("XU1".into(), line.into(), 19200)]);
            terminal.feed(&at_9600(line, &[0]));
            terminal.settle(f64::INFINITY);
            let time = terminal.lines("XU1", line, false)[0].time;
            assert!(
                (time - (1e-3 + 9.5 / 19200.0)).abs() < 1e-9,
                "{line}: {time}"
            );
        }
    }

    #[test]
    fn every_line_but_usb_has_a_baud() {
        let with_baud = |name: &str| -> Vec<String> {
            let lines = of(name).into_iter().map(|l| l.tab);
            lines.filter(|tab| has_baud(tab)).collect()
        };
        assert_eq!(with_baud("arduino_uno"), [USART0]);
        assert_eq!(with_baud("esp32c3_devkit"), ["UART0", "UART1"]);
        assert_eq!(with_baud("esp32_devkit_v1"), ["UART0", "UART1", "UART2"]);
        assert_eq!(with_baud("arduino_nano"), [USART0]);
        assert_eq!(with_baud("arduino_mega"), USARTS);
    }

    #[test]
    fn a_mega_has_four_lines_and_is_typed_into_on_its_first() {
        for name in ["arduino_mega", "atmega2560"] {
            let lines = of(name);
            let keys: Vec<(&str, &str)> = lines.iter().map(|l| (&*l.key, &*l.tab)).collect();
            assert_eq!(
                keys,
                [
                    ("", "USART0"),
                    ("usart1", "USART1"),
                    ("usart2", "USART2"),
                    ("usart3", "USART3"),
                ],
                "{name}"
            );
            let library = simf_components::Library::new(Vec::new());
            let def = library.load(name).unwrap().unwrap();
            assert_eq!(typed_line(&def, &lines), Some(&lines[0]), "{name}");
        }
    }

    #[test]
    fn each_line_of_a_mega_keeps_its_own_bytes() {
        let mut terminal = Terminal::default();
        terminal.feed(&[
            at(1.0, "XM:mcu:chip USART0 sent 0x61 'a'"),
            at(1.1, "XM:mcu:chip USART3 sent 0x62 'b'"),
            at(1.2, "XM:mcu:chip USART1 sent 0x63 'c'"),
            at(1.3, "XM:mcu:chip USART3 sent 0x64 'd'"),
            at(1.4, "XM:mcu:chip USART2 received 0x65 'e'"),
        ]);
        let bytes = |line| terminal.bytes("XM", line);
        assert_eq!(bytes("USART0"), b"a");
        assert_eq!(bytes("USART1"), b"c");
        assert_eq!(bytes("USART2"), b"");
        assert_eq!(bytes("USART3"), b"bd");
        assert_eq!(terminal.last_received("XM", "USART2"), Some(1.4));
        assert_eq!(terminal.last_received("XM", "USART0"), None);
    }

    #[test]
    fn a_chip_s_bytes_are_kept_under_its_part_s_shown_name() {
        let mut terminal = Terminal::default();
        terminal.name_parts(vec![("XUno1".into(), "Uno1".into())]);
        terminal.feed(&sending("XUNO1", 1.0, 0.5, b"hi\n"));
        terminal.feed(&sending("XU2", 1.0, 0.5, b"yo\n"));
        assert_eq!(terminal.text("Uno1", USART0), "hi\n");
        assert_eq!(
            terminal.text("XU2", USART0),
            "yo\n",
            "a name not in the table is kept"
        );
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["Uno1", "XU2"]);
        // Clearing forgets the bytes, not the names.
        terminal.clear();
        terminal.feed(&sending("XUno1", 2.0, 0.5, b"a"));
        assert_eq!(terminal.text("uno1", USART0), "a");
    }

    #[test]
    fn a_line_is_timed_by_its_first_byte_and_the_last_may_be_unfinished() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 0.5, b"ab\r\n\ncd"));
        let lines = terminal.lines("x1", USART0, false);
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
        let lines = terminal.lines("X1", USART0, false);
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[2].time, lines[2].bytes), (3.5, &b"cde\n"[..]));
        assert!(terminal.lines("X9", USART0, true).is_empty());
        assert!(Terminal::default().lines("X1", USART0, true).is_empty());
    }

    #[test]
    fn echo_puts_each_typed_line_at_its_time() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 1.0, b"a\nb\n"));
        terminal.typed("X1", USART0, 2.5, b"hi\n");
        terminal.typed("X1", USART0, 3.0, b"yo");
        assert_eq!(
            texts(&terminal.lines("X1", USART0, true)),
            [
                (1.0, "a".to_string(), false),
                (2.5, "hi".to_string(), true),
                (3.0, "b".to_string(), false),
                (3.0, "yo".to_string(), true),
                // "yo" was typed while "b" was open: what came after it is a line.
                (4.0, String::new(), false),
            ]
        );
        assert_eq!(texts(&terminal.lines("X1", USART0, false)).len(), 2);
        // A part typed into that sent nothing still has its echo, and is not a part
        // that sent.
        terminal.typed("X2", USART0, 0.5, b"x\n");
        assert_eq!(
            texts(&terminal.lines("X2", USART0, true)),
            [(0.5, "x".to_string(), true)]
        );
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["X1"]);
    }

    #[test]
    fn a_typed_line_ends_the_line_the_chip_had_begun() {
        // The sketch asks "Name? " with no newline; "bob" is typed; it answers.
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 0.1, b"Name? "));
        terminal.typed("X1", USART0, 5.0, b"bob\n");
        terminal.feed(&sending("X1", 6.0, 0.1, b"Hi bob\n"));
        assert_eq!(
            texts(&terminal.lines("X1", USART0, true)),
            [
                (1.0, "Name? ".to_string(), false),
                (5.0, "bob".to_string(), true),
                (6.0, "Hi bob".to_string(), false),
            ]
        );
        // Without Echo, nothing typed shows: the chip's text is one line.
        assert_eq!(
            texts(&terminal.lines("X1", USART0, false)),
            [(1.0, "Name? Hi bob".to_string(), false)]
        );
        // A line typed between two lines the chip ended ends nothing; two typed lines
        // before one byte end its line once.
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 1.0, 1.0, b"a\n"));
        terminal.typed("X1", USART0, 2.5, b"x\n");
        terminal.typed("X1", USART0, 2.6, b"y\n");
        terminal.feed(&sending("X1", 3.0, 1.0, b"b\n"));
        let lines = terminal.lines("X1", USART0, true);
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
        terminal.typed("X2", USART0, 1.0, b"t\n");
        let merged: Vec<(&str, f64, String, bool)> = terminal
            .merged(&[
                ("x2", USART0, true),
                ("X1", USART0, false),
                ("X9", USART0, true),
            ])
            .into_iter()
            .map(|(p, _, l)| (p, l.time, View::Text.render(l.bytes), l.typed))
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
        assert_eq!(terminal.last_sent("X1", USART0), None);
        assert!(!lamp(None, 1.0));
        terminal.feed(&[
            at(1.0, "X1:chip USART0 sent 0x41 'A'"),
            at(1.2, "X1:chip USART0 received 0x42 'B' (frame error)"),
            at(1.3, "X1:chip USART0 received 0x43 'C'"),
            at(1.4, "X1:chip SPI master sent 0x12, received 0x34"),
        ]);
        assert_eq!(terminal.last_sent("x1", USART0), Some(1.0));
        assert_eq!(terminal.last_received("X1", USART0), Some(1.3));
        assert_eq!(terminal.bytes("X1", USART0), b"A");
        let tx = terminal.last_sent("X1", USART0);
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
        assert_eq!(terminal.last_received("X2", USART0), Some(2.0));
    }

    #[test]
    fn clear_forgets_one_part_and_the_times_go_with_the_bytes() {
        let mut terminal = Terminal::default();
        terminal.feed(&sending("X1", 0.0, 1.0, b"a\n"));
        terminal.feed(&sending("X2", 0.0, 1.0, b"b\n"));
        terminal.typed("X1", USART0, 0.5, b"t\n");
        terminal.clear_part("x1", USART0);
        assert!(terminal.lines("X1", USART0, true).is_empty());
        assert_eq!(terminal.lines("X2", USART0, false).len(), 1);
        // The newest bytes are kept with their own times.
        let mut terminal = Terminal::default();
        let first: Vec<Event> = (0..TERMINAL_BYTES)
            .map(|k| at(k as f64, "X1:chip USART0 sent 0x61 'a'"))
            .collect();
        terminal.feed(&first);
        terminal.feed(&sending("X1", 1e6, 1.0, b"\nb"));
        let lines = terminal.lines("X1", USART0, false);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time, 2.0);
        assert_eq!(lines[1].time, 1e6 + 1.0);
        // So is what was typed, a whole line at a time, the newest always.
        terminal.typed("X1", USART0, 0.0, &vec![b'x'; TERMINAL_BYTES]);
        terminal.typed("X1", USART0, 1.0, b"y");
        let typed: Vec<f64> = terminal
            .lines("X1", USART0, true)
            .iter()
            .filter(|l| l.typed)
            .map(|l| l.time)
            .collect();
        assert_eq!(typed, [1.0]);
        terminal.typed("X1", USART0, 2.0, &vec![b'z'; TERMINAL_BYTES + 1]);
        let typed = terminal
            .lines("X1", USART0, true)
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
            rx: None,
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
            ("serial.baud", "250001"),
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
            problems[0].contains("`serial.baud` is `250001`"),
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
            on: Vec::new(),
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
        assert_eq!(terminal.bytes("x1", USART0), b"h\r\n\xff");
        assert_eq!(terminal.text("X1", USART0), "h\n\\xFF");
        assert_eq!(terminal.text("X2", USART0), "A");
        assert_eq!(terminal.bytes("X3", USART0), [0x41]);
        assert_eq!(terminal.text("X9", USART0), "");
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
        assert_eq!(terminal.bytes("X1", USART0).len(), TERMINAL_BYTES);
        terminal.feed(&[sent(b'b'), sent(b'c')]);
        let kept = terminal.bytes("X1", USART0);
        assert_eq!(kept.len(), TERMINAL_BYTES);
        assert_eq!(&kept[kept.len() - 3..], b"abc");
        assert_eq!(terminal.bytes("X2", USART0), b"A");
    }

    #[test]
    fn an_esp32c3_s_lines_are_kept_apart() {
        let mut terminal = Terminal::default();
        terminal.name_parts(vec![("XDevKit1".into(), "DevKit1".into())]);
        terminal.feed(&[
            at(1.0, "XDevKit1:c3:chip UART0 sent 0x68 'h'"),
            at(2.0, "XDevKit1:c3:chip USB Serial/JTAG sent 0x69 'i'"),
            at(3.0, "XDevKit1:c3:chip UART1 received 0x41 'A'"),
            at(4.0, "X2:chip USART0 sent 0x41 'A'"),
            at(5.0, "XDevKit1:c3:chip UART0 received 0x42 'B'"),
            at(6.0, "XDevKit1:c3:chip SPI2 sent 0x12"),
        ]);
        // An ESP32 has a third.
        let mut third = Terminal::default();
        third.feed(&[at(1.0, "X1:chip UART2 sent 0x7a 'z'")]);
        assert_eq!(third.text("X1", "UART2"), "z");
        assert_eq!(terminal.text("DevKit1", "UART0"), "h");
        assert_eq!(terminal.text("devkit1", "usb serial/jtag"), "i");
        assert_eq!(terminal.text("DevKit1", "UART1"), "");
        assert_eq!(terminal.last_received("DevKit1", "UART1"), Some(3.0));
        assert_eq!(terminal.last_received("DevKit1", "UART0"), Some(5.0));
        assert_eq!(terminal.last_sent("DevKit1", "USB Serial/JTAG"), Some(2.0));
        assert_eq!(terminal.text("X2", USART0), "A");
        assert_eq!(
            terminal.ports().collect::<Vec<_>>(),
            [
                ("DevKit1", "c3:chip", "UART0"),
                ("DevKit1", "c3:chip", "USB Serial/JTAG"),
                ("X2", "chip", "USART0")
            ]
        );
        assert_eq!(terminal.parts().collect::<Vec<_>>(), ["DevKit1", "X2"]);
        // Clear forgets one line of a part.
        terminal.clear_part("DevKit1", "UART0");
        assert_eq!(terminal.text("DevKit1", "UART0"), "");
        assert_eq!(terminal.text("DevKit1", "USB Serial/JTAG"), "i");
        // The combined log names a line when its part has more than one.
        terminal.feed(&[at(7.0, "XDevKit1:c3:chip UART0 sent 0x0a '\\n'")]);
        let merged: Vec<(&str, &str, f64)> = terminal
            .merged(&[("DevKit1", "UART0", false), ("X2", USART0, false)])
            .into_iter()
            .map(|(p, l, line)| (p, l, line.time))
            .collect();
        assert_eq!(merged, [("X2", "USART0", 4.0), ("DevKit1", "UART0", 7.0)]);
    }

    #[test]
    fn two_chips_of_a_part_are_kept_apart() {
        let mut terminal = Terminal::default();
        terminal.feed(&[
            at(1.0, "X1:a:chip USART0 sent 0x68 'h'"),
            at(2.0, "X1:b:chip USART0 sent 0x69 'i'"),
            at(3.0, "X1:B:chip USART0 received 0x41 'A'"),
        ]);
        assert_eq!(terminal.text("X1", "a:chip USART0"), "h");
        assert_eq!(terminal.text("x1", "B:chip usart0"), "i");
        assert_eq!(terminal.last_received("X1", "a:chip USART0"), None);
        assert_eq!(terminal.last_received("X1", "b:chip USART0"), Some(3.0));
        assert_eq!(terminal.text("X1", "c:chip USART0"), "");
        // Typed before the chip sent anything: the same line once it does.
        for (part, line) in [("X2", USART0), ("X3", "a:chip USART0")] {
            terminal.typed(part, line, 1.0, b"t\n");
            terminal.feed(&[at(2.0, &format!("{part}:a:chip USART0 sent 0x79 'y'"))]);
            let lines = texts(&terminal.lines(part, line, true));
            assert_eq!(
                lines,
                [(1.0, "t".into(), true), (2.0, "y".into(), false)],
                "{part}"
            );
        }
    }

    #[test]
    fn uart1s_pin_is_a_setting_of_its_line_alone() {
        let set = MonitorSettings {
            rx: Some(5),
            ..MonitorSettings::default_at(115_200)
        };
        for key in ["uart1", "b:chip:uart1"] {
            let written = set.written_line(&BTreeMap::new(), key, 115_200);
            assert_eq!(written[&format!("serial.{key}.rx")], "gpio5");
            let read = MonitorSettings::of_line(&written, key, 115_200);
            assert_eq!(read, (set, vec![]));
        }
    }

    #[test]
    fn a_boards_gpios_are_those_on_its_pins_but_the_flashs() {
        let library = simf_components::Library::new(Vec::new());
        let gpios = |name: &str, chip: &str| -> Vec<u8> {
            let def = library.load(name).unwrap().unwrap();
            let found = chip_gpios(&def, chip);
            found.into_iter().map(|(n, _)| n).collect()
        };
        let bare: Vec<u8> = (0..=11).chain(18..=21).collect();
        assert_eq!(gpios("esp32c3", "chip"), bare);
        let board: Vec<u8> = (0..=10).chain(18..=21).collect();
        assert_eq!(gpios("esp32c3_devkit", "c3:chip"), board);
        let def = library.load("esp32c3_devkit").unwrap().unwrap();
        assert!(chip_gpios(&def, "c3:chip").contains(&(20, "rx".into())));
        assert_eq!(gpios("arduino_uno", "chip"), Vec::<u8>::new());
    }

    #[test]
    fn a_setting_of_a_chip_the_part_has_not_is_named() {
        let map: BTreeMap<String, String> = [
            ("serial.view", "hex"),
            ("serial.b:chip:usart0.view", "hex"),
            ("serial.gone:chip:usart0.view", "hex"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(MonitorSettings::from_map(&map).1, Vec::<String>::new());
        let line = |key: &str| ChipLine {
            key: key.into(),
            chip: String::new(),
            line: String::new(),
            tab: String::new(),
            any_pin: false,
        };
        assert_eq!(
            unused_keys(&map, &[line(""), line("b:chip:usart0")]),
            ["`serial.gone:chip:usart0.view` is of no line of this part's chips"]
        );
    }

    #[test]
    fn a_serial_table_types_into_the_chip_on_its_pin() {
        let first = |channel: &str, chips: &[(&str, &str, &str)]| -> (String, Option<String>) {
            let mut text = format!(
                "format = 1\n[component]\nname = \"t\"\npins = [\"a\", \"b\"]\n\
                 [serial]\npin = \"a\"\nr = \"1k\"\nchannel = \"{channel}\"\n"
            );
            for (name, model, connect) in chips {
                text.push_str(&format!(
                    "[[mcu]]\nname = \"{name}\"\nmodel = \"{model}\"\nconnect = {{ {connect} }}\n"
                ));
            }
            let def = ComponentDef::parse(&text, "t.toml").unwrap();
            let lines = chip_lines(&def);
            let typed = typed_line(&def, &lines).map(|l| l.tab.clone());
            (lines[0].tab.clone(), typed)
        };
        let is = |tab: &str| (tab.to_string(), Some(tab.to_string()));
        // On the pin, both: the one that receives there, not the other's TXD.
        assert_eq!(
            first(
                "USART0",
                &[
                    ("one", "atmega328p", "pd1 = \"a\""),
                    ("two", "atmega328p", "pd0 = \"a\""),
                ]
            ),
            is("two USART0")
        );
        // One without the channel's line cannot be it.
        assert_eq!(
            first(
                "UART0",
                &[
                    ("avr", "atmega328p", "pd0 = \"a\""),
                    ("c3", "esp32c3", "gpio4 = \"a\""),
                ]
            )
            .1
            .as_deref(),
            Some("c3 UART0")
        );
        // A chip with nothing on the pin is not taken for one that has.
        assert_eq!(
            first(
                "UART0",
                &[
                    ("one", "esp32c3", "gpio4 = \"b\""),
                    ("two", "esp32c3", "gpio4 = \"a\""),
                ]
            )
            .1
            .as_deref(),
            Some("two UART0")
        );
        // None on the pin (one behind another part): the first with the line.
        assert_eq!(
            first(
                "USART0",
                &[
                    ("one", "atmega328p", "pd0 = \"b\""),
                    ("two", "atmega328p", "pd0 = \"b\""),
                ]
            ),
            is("one USART0")
        );
    }

    #[test]
    fn a_chip_has_its_own_serial_lines() {
        let tabs = |name| -> Vec<String> { of(name).into_iter().map(|l| l.tab).collect() };
        for c3 in ["esp32c3", "esp32c3_devkit"] {
            assert_eq!(tabs(c3), ["USB Serial/JTAG", "UART0", "UART1"]);
        }
        for esp32 in ["esp32", "esp32_devkit_v1"] {
            assert_eq!(tabs(esp32), ["UART0", "UART1", "UART2"]);
            let library = simf_components::Library::new(Vec::new());
            let def = library.load(esp32).unwrap().unwrap();
            let lines = of(esp32);
            assert_eq!(typed_line(&def, &lines), Some(&lines[0]));
            // None has a pin to choose: UART1 and UART2 are only listened to.
            assert!(!lines.iter().any(is_uart1));
        }
        for avr in ["atmega328p", "arduino_uno"] {
            assert_eq!(tabs(avr), ["USART0"]);
        }
        assert!(tabs("led").is_empty());
        // The ATmega328P's line keeps the keys it always had (`serial.view`); the C3's
        // have their own (`serial.uart0.view`).
        let keys: Vec<String> = of("esp32c3").into_iter().map(|l| l.key).collect();
        assert_eq!(keys, ["usb", "uart0", "uart1"]);
        let keys: Vec<String> = of("esp32").into_iter().map(|l| l.key).collect();
        assert_eq!(keys, ["uart0", "uart1", "uart2"]);
        assert_eq!(of("atmega328p")[0].key, "");
    }

    #[test]
    fn a_setting_for_lines_the_chip_has_not_is_named() {
        let map: BTreeMap<String, String> = [
            ("serial.baud", "9600"),
            ("serial.shown", "false"),
            ("serial.uart0.view", "hex"),
            ("serial.usb.echo", "true"),
            ("other.key", "1"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        // An ESP32-C3 reads its lines' keys; `serial.baud` is of no line of it.
        assert_eq!(
            unused_keys(&map, &of("esp32c3")),
            [
                "`serial.baud` is read by no line of this chip: each has its own \
              (`serial.uart0.baud`, `serial.usb.baud`, …)"
            ]
        );
        // An ESP32 has UART0 to UART2.
        assert_eq!(
            unused_keys(&map, &of("esp32")),
            [
                "`serial.baud` is read by no line of this chip: each has its own \
              (`serial.uart0.baud`, `serial.uart1.baud`, …)"
            ]
        );
        // An ATmega328P has one line: the lines' keys are an ESP32-C3's.
        assert_eq!(
            unused_keys(&map, &of("atmega328p")),
            [
                "`serial.uart0.view` is a setting of an ESP32's lines: this chip has one \
                 line, set as `serial.view`",
                "`serial.usb.echo` is a setting of an ESP32's lines: this chip has one line, \
                 set as `serial.echo`",
            ]
        );
    }

    #[test]
    fn each_line_of_a_chip_has_its_own_settings() {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        // UART0 at its component's 115200 by default: written only when it differs.
        let base = MonitorSettings::default_at(115_200);
        assert_eq!(base.baud, 115_200);
        let uart0 = MonitorSettings {
            view: View::Hex,
            baud: 9600,
            ..base
        };
        let written = uart0.written_line(&map(&[("a", "1")]), "uart0", 115_200);
        assert_eq!(
            written,
            map(&[
                ("a", "1"),
                ("serial.uart0.baud", "9600"),
                ("serial.uart0.view", "hex")
            ])
        );
        assert_eq!(
            MonitorSettings::of_line(&written, "uart0", 115_200),
            (uart0, vec![])
        );
        // Another line keeps its own; the part's pane setting (`shown`) is the part's.
        let usb = MonitorSettings {
            echo: true,
            shown: false,
            ..base
        };
        let both = usb.written_line(&written, "usb", 115_200);
        assert_eq!(both["serial.usb.echo"], "true");
        assert_eq!(both["serial.shown"], "false");
        assert!(!both.contains_key("serial.usb.shown"));
        assert_eq!(
            MonitorSettings::of_line(&both, "uart0", 115_200).0.view,
            View::Hex
        );
        assert!(!MonitorSettings::of_line(&both, "uart0", 115_200).0.shown);
        assert!(MonitorSettings::of_line(&both, "usb", 115_200).0.echo);
        // Back to the defaults: that line's keys go.
        let back = base.written_line(&both, "uart0", 115_200);
        assert!(
            !back.keys().any(|k| k.starts_with("serial.uart0.")),
            "{back:?}"
        );
        // The lines' keys are not the part-level reader's mistakes; unknown ones are.
        assert_eq!(MonitorSettings::from_map(&both).1, Vec::<String>::new());
        let wrong = map(&[("serial.uart9.view", "hex"), ("serial.uart0.size", "3")]);
        assert_eq!(MonitorSettings::from_map(&wrong).1.len(), 1);
        assert_eq!(
            MonitorSettings::of_line(&wrong, "uart0", 115_200).1.len(),
            1
        );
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
