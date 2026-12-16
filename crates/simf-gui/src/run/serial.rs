//! The serial terminal of a live run: what each chip sent over USART0 (read from the
//! run's events), what can be typed where (a board's USB-serial line, any `uart()`
//! source), and the lines a live run adds to the netlist for a board's USB-serial line.

use std::collections::HashSet;

use simf_core::Event;
use simf_schematic::{Catalog, Generated, ItemId, LineSource, PartKind, Schematic};

/// What follows a line typed into the terminal: the choices of Arduino's Serial Monitor.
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
    /// Every choice, in the order the terminal lists them.
    pub const ALL: [Ending; 3] = [Ending::None, Ending::Newline, Ending::Both];

    /// The bytes it adds.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Ending::None => b"",
            Ending::Newline => b"\n",
            Ending::Both => b"\r\n",
        }
    }

    /// Its name in the terminal.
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

/// The baud rates the terminal offers (Arduino's Serial Monitor's common ones).
pub const BAUDS: [u32; 9] = [300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200];

/// The baud rate a terminal starts at, `Serial.begin(9600)`'s.
pub const DEFAULT_BAUD: u32 = 9600;

/// What the chips of a run sent over USART0, by part (the name before the first `:` of
/// the event, `X1` of `X1:chip USART0 sent 0x68 'h'`), in the order they first sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Terminal {
    received: Vec<(String, Vec<u8>)>,
}

/// The most bytes the terminal keeps of one part: the newest (a sketch that prints in a
/// loop sends kilobytes a second, and goes on as long as the run does).
pub const TERMINAL_BYTES: usize = 64 * 1024;

impl Terminal {
    /// Takes the bytes sent in `events`.
    pub fn feed(&mut self, events: &[Event]) {
        for event in events {
            let Some((who, data)) = simf_avr::usart_sent(&event.what) else {
                continue;
            };
            let part = who.split(':').next().unwrap_or(who);
            // A 9-bit frame's ninth bit is not a byte's: the terminal shows the low eight.
            let byte = (data & 0xff) as u8;
            match self.received.iter_mut().find(|(p, _)| p == part) {
                Some((_, bytes)) => bytes.push(byte),
                None => self.received.push((part.to_string(), vec![byte])),
            }
        }
        for (_, bytes) in &mut self.received {
            if bytes.len() > TERMINAL_BYTES {
                bytes.drain(..bytes.len() - TERMINAL_BYTES);
            }
        }
    }

    /// The parts that sent something, in the order they first did.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.received.iter().map(|(p, _)| p.as_str())
    }

    /// The bytes `part` sent (none if it sent none).
    pub fn bytes(&self, part: &str) -> &[u8] {
        self.received
            .iter()
            .find(|(p, _)| p.eq_ignore_ascii_case(part))
            .map_or(&[], |(_, b)| b.as_slice())
    }

    /// What `part` sent, as the terminal shows it: see [`shown`].
    pub fn text(&self, part: &str) -> String {
        shown(self.bytes(part))
    }

    /// Forgets everything received.
    pub fn clear(&mut self) {
        self.received.clear();
    }
}

/// Bytes as a terminal shows them: printable ASCII as itself, `\n` and `\t` as they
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

/// A board's USB-serial line a live run adds: the part, and the `uart()` source that
/// types into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbLine {
    /// The board's part name.
    pub part: String,
    /// The source's name (`VUSB_XUNO`).
    pub source: String,
}

/// Adds to `generated`, before its `.end`, the USB-serial line of each part whose
/// component has one (`[serial]`): a `uart()` source with no text at `baud`, behind the
/// component's resistance to its pin, which the terminal types into. The lines name the
/// part as where they come from, so that an error on them points at it. Names that the
/// schematic uses already get a number after them.
pub fn add_usb_lines(
    schematic: &Schematic,
    catalog: &Catalog,
    generated: &mut Generated,
    baud: u32,
) -> Vec<UsbLine> {
    let mut taken: HashSet<String> = schematic
        .parts
        .iter()
        .map(|p| p.name.to_ascii_lowercase())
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
        let net = net.name.clone();
        let source = fresh(format!("VUSB_{}", part.name));
        let resistor = fresh(format!("RUSB_{}", part.name));
        let node = fresh(format!("usb_{}", part.name.to_ascii_lowercase()));
        added.push((
            part.id,
            format!(
                "* {}'s USB-serial line (live runs only): the terminal types into {} through {}",
                part.name, serial.pin, serial.r
            ),
        ));
        added.push((part.id, format!("{source} {node} 0 uart(\"\" baud={baud})")));
        added.push((part.id, format!("{resistor} {node} {net} {}", serial.r)));
        lines.push(UsbLine {
            part: part.name.clone(),
            source,
        });
    }
    if added.is_empty() {
        return lines;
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
    lines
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
