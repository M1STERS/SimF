//! The `uart()` waveform, a SimF extension: a source that types text into a circuit as
//! a serial line would, built as a piecewise-linear waveform.
//!
//! `uart("text" baud=9600 [v=5] [low=0] [bits=8] [parity=none|even|odd] [stop=1]
//! [delay=0] [gap=0] [tr=10n])`: the line idles at `v` from t = 0; each byte of the
//! text is a frame (a start bit at `low`, `bits` data bits LSB first, the parity bit,
//! `stop` stop bits at `v`), the first from `delay`, each next `gap` seconds after the
//! one before ends. Each change of level begins at its bit's start and takes `tr`. The
//! text takes the escapes `\n`, `\r`, `\t`, `\\`, `\"` and `\xHH`.

use simf_expr::parse_value;

/// The serial line of a `uart()` source: its bit rate, levels, frame format, delay,
/// gap and rise time. It makes the waveform of the source's text, and the frames of
/// more bytes typed into the line while a transient runs ([`Uart::frames`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Uart {
    bytes: Vec<u8>,
    baud: f64,
    high: f64,
    low: f64,
    bits: u32,
    /// `Some(odd)` with a parity bit.
    parity: Option<bool>,
    stops: u32,
    delay: f64,
    gap: f64,
    rise: f64,
}

/// How to write it, for the errors.
const USAGE: &str = "expected uart(\"text\" baud=… [v=5] [low=0] [bits=8] \
                     [parity=none|even|odd] [stop=1] [delay=0] [gap=0] [tr=10n])";

impl Uart {
    /// Reads `( "text" option=value … )` from `tokens` (those after `uart`): the
    /// waveform, and the tokens after the `)`.
    pub(crate) fn parse(tokens: &[String]) -> Result<(Self, &[String]), String> {
        let [open, text, rest @ ..] = tokens else {
            return Err(USAGE.to_string());
        };
        if open != "(" || text == ")" || rest.first().is_some_and(|t| t == "=") {
            return Err(USAGE.to_string());
        }
        let mut uart = Self {
            bytes: unescape(text)?,
            baud: 0.0,
            high: 5.0,
            low: 0.0,
            bits: 8,
            parity: None,
            stops: 1,
            delay: 0.0,
            gap: 0.0,
            rise: 10e-9,
        };
        let mut rest = rest;
        loop {
            match rest {
                [close, tail @ ..] if close == ")" => {
                    rest = tail;
                    break;
                }
                [name, eq, value, tail @ ..] if eq == "=" => {
                    uart.set(name, value)?;
                    rest = tail;
                }
                [] => return Err("missing `)` after uart(".to_string()),
                _ => return Err(USAGE.to_string()),
            }
        }
        uart.check()?;
        Ok((uart, rest))
    }

    /// Option `name` is `value`.
    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let lower = name.to_ascii_lowercase();
        if lower == "parity" {
            self.parity = match value.to_ascii_lowercase().as_str() {
                "none" => None,
                "even" => Some(false),
                "odd" => Some(true),
                _ => {
                    return Err(format!(
                        "uart()'s parity must be none, even or odd, not `{value}`"
                    ));
                }
            };
            return Ok(());
        }
        let number = parse_value(value)
            .ok_or_else(|| format!("uart()'s {name} must be a number, not `{value}`"))?;
        let whole = |what: &str| -> Result<u32, String> {
            if number.fract() == 0.0 && (0.0..=16.0).contains(&number) {
                Ok(number as u32)
            } else {
                Err(format!(
                    "uart()'s {what} must be a whole number, not `{value}`"
                ))
            }
        };
        match lower.as_str() {
            "baud" => self.baud = number,
            "v" => self.high = number,
            "low" => self.low = number,
            "bits" => self.bits = whole("bits")?,
            "stop" => self.stops = whole("stop")?,
            "delay" => self.delay = number,
            "gap" => self.gap = number,
            "tr" => self.rise = number,
            _ => return Err(format!("uart() has no option `{name}`")),
        }
        Ok(())
    }

    /// The options make a waveform.
    fn check(&self) -> Result<(), String> {
        if !(self.baud > 0.0 && self.baud.is_finite()) {
            return Err("uart() needs a positive baud=…, the bit rate".to_string());
        }
        if !(5..=9).contains(&self.bits) {
            return Err(format!("uart()'s bits must be 5 to 9, not {}", self.bits));
        }
        if !(1..=2).contains(&self.stops) {
            return Err(format!("uart()'s stop must be 1 or 2, not {}", self.stops));
        }
        for (name, value) in [("delay", self.delay), ("gap", self.gap)] {
            if !(value >= 0.0 && value.is_finite()) {
                return Err(format!("uart()'s {name} must not be negative"));
            }
        }
        let bit = 1.0 / self.baud;
        if !(self.rise > 0.0 && self.rise < bit) {
            return Err(format!(
                "uart()'s tr must be more than 0 and less than a bit ({bit:e} s)"
            ));
        }
        if let Some(&byte) = self
            .bytes
            .iter()
            .find(|&&b| self.bits < 8 && u32::from(b) >> self.bits != 0)
        {
            return Err(format!(
                "uart()'s byte 0x{byte:02x} does not fit in {} bits",
                self.bits
            ));
        }
        Ok(())
    }

    /// The levels of a frame of `byte`, from its start bit to its last stop bit.
    fn frame(&self, byte: u8) -> Vec<bool> {
        let mut levels = vec![false];
        let data: Vec<bool> = (0..self.bits)
            .map(|k| u16::from(byte) >> k & 1 != 0)
            .collect();
        levels.extend(&data);
        if let Some(odd) = self.parity {
            let ones = data.iter().filter(|&&b| b).count();
            levels.push((ones % 2 == 1) ^ odd);
        }
        levels.extend((0..self.stops).map(|_| true));
        levels
    }

    /// The waveform's (time, value) points.
    pub(crate) fn points(&self) -> Vec<(f64, f64)> {
        let mut points = vec![(0.0, self.high)];
        self.extend(&mut points, &self.bytes, self.delay);
        points
    }

    /// The points of the frames of `bytes` sent from `start` on, the line idling at its
    /// high level from `start`, each frame `gap` after the one before; and the time the
    /// last frame ends, from which the next bytes can be sent. The points begin with
    /// `(start, v)`, so that they can be added to the source's waveform at the run's
    /// time ([`Simulator::append_waveform`](simf_core::Simulator::append_waveform)).
    /// They start no earlier than the netlist's own text ends ([`Uart::text_end`]),
    /// so that its last stop bit keeps its length.
    pub fn frames(&self, bytes: &[u8], start: f64) -> (Vec<(f64, f64)>, f64) {
        let start = start.max(self.text_end());
        let mut points = vec![(start, self.high)];
        let end = self.extend(&mut points, bytes, start);
        (points, end)
    }

    /// The same line typed into at `baud` from now on: what [`frames`](Self::frames)
    /// makes then has bits of that length. The netlist's own text keeps its rate, so
    /// [`text_end`](Self::text_end) must have passed (`frames` of the line as it was
    /// written waits for it).
    pub fn at_baud(&self, baud: f64) -> Result<Self, String> {
        let mut uart = self.clone();
        uart.bytes.clear();
        uart.baud = baud;
        // An edge no longer than a tenth of a bit, for a rate the written one is too
        // slow for.
        if baud > 0.0 {
            uart.rise = uart.rise.min(0.1 / baud);
        }
        uart.check()?;
        Ok(uart)
    }

    /// When the last frame of the netlist's text ends (its last stop bit), or 0 for
    /// an empty text.
    pub fn text_end(&self) -> f64 {
        if self.bytes.is_empty() {
            0.0
        } else {
            self.extend(&mut Vec::new(), &self.bytes, self.delay)
        }
    }

    /// Appends to `points` (which end at the high level, the line idling) the frames
    /// of `bytes`, the first starting at `start`. Returns when the last one ends.
    fn extend(&self, points: &mut Vec<(f64, f64)>, bytes: &[u8], start: f64) -> f64 {
        let bit = 1.0 / self.baud;
        let volts = |high: bool| if high { self.high } else { self.low };
        let mut level = true;
        let mut start = start;
        let mut end = start;
        for &byte in bytes {
            let levels = self.frame(byte);
            for (k, &l) in levels.iter().enumerate() {
                if l != level {
                    let t = start + k as f64 * bit;
                    if points.last().is_some_and(|&(at, _)| t > at) {
                        points.push((t, volts(level)));
                    }
                    points.push((t + self.rise, volts(l)));
                    level = l;
                }
            }
            end = start + levels.len() as f64 * bit;
            // As before `frames` existed, so that the waveforms do not change.
            start += levels.len() as f64 * bit + self.gap;
        }
        end
    }
}

/// The bytes of a `uart()` text, with its escapes.
fn unescape(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buffer = [0; 4];
            bytes.extend(c.encode_utf8(&mut buffer).bytes());
            continue;
        }
        match chars.next() {
            Some('n') => bytes.push(b'\n'),
            Some('r') => bytes.push(b'\r'),
            Some('t') => bytes.push(b'\t'),
            Some('\\') => bytes.push(b'\\'),
            Some('"') => bytes.push(b'"'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte = (hex.len() == 2)
                    .then(|| u8::from_str_radix(&hex, 16).ok())
                    .flatten()
                    .ok_or_else(|| {
                        format!("`\\x{hex}` in uart()'s text needs two hexadecimal digits")
                    })?;
                bytes.push(byte);
            }
            Some(other) => {
                return Err(format!("unknown escape `\\{other}` in uart()'s text"));
            }
            None => return Err("uart()'s text ends with a lone `\\`".to_string()),
        }
    }
    Ok(bytes)
}
