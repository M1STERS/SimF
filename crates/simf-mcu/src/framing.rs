//! How a chip's asynchronous serial line sends its frames: the words an event says it
//! with, and their reader.

use std::fmt;

/// The rate and shape of a UART's frames: a start bit, the data (lowest bit first), a
/// parity bit if any, and the stop bits.
///
/// A chip gives it as an event before the first byte it sends with it: `UART0 sends at
/// 115200 baud, 8N1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    /// Bits a second, as the chip's clock and dividers make it (117647 for the 115200 of
    /// an ATmega328P at 16 MHz).
    pub baud: f64,
    /// Data bits: 5 to 9.
    pub data: u8,
    /// The parity bit, if any: `Some(true)` odd.
    pub parity: Option<bool>,
    /// The stop bits in half bits: 2, 3 or 4.
    pub half_stops: u8,
}

impl Framing {
    /// Bits a frame takes, the stop bits included.
    pub fn bits(&self) -> f64 {
        f64::from(1 + self.data + u8::from(self.parity.is_some()))
            + 0.5 * f64::from(self.half_stops)
    }

    /// What an event of `line` (`USART0`) says of it.
    pub fn event(&self, line: &str) -> String {
        format!("{line} sends at {self}")
    }

    /// What an event says, if it is one of [`Framing::event`]'s: who sends (`X1:chip` in
    /// a netlist's events; empty when nothing comes before), its line, one of `lines`,
    /// and how.
    pub fn read<'a>(
        words: &'a str,
        lines: &[&'static str],
    ) -> Option<(&'a str, &'static str, Self)> {
        let (sender, how) = words.split_once(" sends at ")?;
        let line = lines.iter().copied().find(|l| sender.ends_with(l))?;
        let who = sender.strip_suffix(line)?;
        // The line's whole name, not the end of a longer one.
        let who = match who.strip_suffix(' ') {
            Some(who) => who,
            None if who.is_empty() => who,
            None => return None,
        };
        let (baud, shape) = how.split_once(" baud, ")?;
        let baud: f64 = baud.parse().ok().filter(|b| *b > 0.0)?;
        let mut shape = shape.chars();
        let data = shape.next()?.to_digit(10).filter(|d| (5..=9).contains(d))? as u8;
        let parity = match shape.next()? {
            'N' => None,
            'E' => Some(false),
            'O' => Some(true),
            _ => return None,
        };
        let half_stops = match shape.as_str() {
            "1" => 2,
            "1.5" => 3,
            "2" => 4,
            _ => return None,
        };
        let framing = Framing {
            baud,
            data,
            parity,
            half_stops,
        };
        Some((who, line, framing))
    }
}

impl fmt::Display for Framing {
    /// `115200 baud, 8N1`, the rate to the nearest baud.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parity = match self.parity {
            None => 'N',
            Some(false) => 'E',
            Some(true) => 'O',
        };
        let stops = match self.half_stops {
            3 => "1.5",
            4 => "2",
            _ => "1",
        };
        write!(f, "{:.0} baud, {}{parity}{stops}", self.baud, self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_framing_reads_back_from_its_event() {
        for data in 5..=9 {
            for parity in [None, Some(false), Some(true)] {
                for half_stops in 2..=4 {
                    let framing = Framing {
                        baud: 117_647.0,
                        data,
                        parity,
                        half_stops,
                    };
                    let words = framing.event("UART1");
                    let read = |w: &str| {
                        Framing::read(w, &["UART0", "UART1"])
                            .map(|(who, line, f)| (who.to_string(), line, f))
                    };
                    assert_eq!(read(&words), Some((String::new(), "UART1", framing)));
                    assert_eq!(
                        read(&format!("X1:c3:chip {words}")),
                        Some(("X1:c3:chip".into(), "UART1", framing))
                    );
                }
            }
        }
        let framing = Framing {
            baud: 115_207.4,
            data: 8,
            parity: None,
            half_stops: 2,
        };
        assert_eq!(framing.event("UART0"), "UART0 sends at 115207 baud, 8N1");
        assert_eq!(framing.bits(), 10.0);
        for other in [
            "UART0 sent 0x41 'A'",
            "USART0 sends at 9600 baud, 8N1",
            "UART0 sends at 0 baud, 8N1",
            "UART0 sends at 9600 baud, 4N1",
            "UART0 sends at 9600 baud, 8X1",
            "UART0 sends at 9600 baud, 8N3",
            "UART0 sends at dawn",
        ] {
            assert_eq!(Framing::read(other, &["UART0"]), None, "{other}");
        }
    }
}
