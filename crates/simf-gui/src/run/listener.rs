//! The Serial monitor's own end of a line: a UART receiver at the monitor's baud, 8 data
//! bits, no parity, 1 stop bit, as a computer's serial port reads a chip's TX pin. At the
//! chip's baud it reads what was sent; at another, what a real one makes of it.

use std::collections::VecDeque;

use simf_mcu::Framing;

/// Bits from a start bit's edge to the middle of the stop bit, the last one read.
const READ_BITS: f64 = 9.5;

/// Reads a chip's TX line at the monitor's baud.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Listener {
    /// The changes of the line's level not read yet: when, and the level from then on.
    edges: VecDeque<(f64, bool)>,
    /// The level before them.
    level: bool,
    /// From when it looks for a start bit.
    free: f64,
    /// The time the line is known up to.
    known: f64,
    /// The end of the last frame.
    ended: f64,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            edges: VecDeque::new(),
            level: true,
            free: 0.0,
            known: 0.0,
            ended: 0.0,
        }
    }
}

impl Listener {
    /// The chip sent `data` in a frame of `framing` that started at `start`, and its event
    /// was at `time`: the bytes the monitor has read by the frame's end at `baud` go to
    /// `read`, each with its time (the event's, when it read the frame as it was sent).
    pub(super) fn frame(
        &mut self,
        (start, time): (f64, f64),
        data: u16,
        framing: &Framing,
        baud: f64,
        read: &mut Vec<(u8, f64)>,
    ) {
        let bit = 1.0 / framing.baud;
        // (Frames back to back touch within rounding. The line may be taken as idle past
        // this start already, when the chip has just gone to a much lower baud.)
        let start = if start < self.ended + 0.01 * bit {
            self.ended.max(start)
        } else {
            start
        };
        let end = start + framing.bits() * bit;
        self.ended = end;
        if self.edges.is_empty() && self.level && self.free <= start && alike(framing, baud) {
            read.push(((data & 0xff) as u8, time));
            self.free = start + READ_BITS / baud;
            self.known = end;
            return;
        }
        let mut last = self.edges.back().map_or(self.level, |&(_, level)| level);
        let mut set = |k: u8, level: bool| {
            if level != last {
                self.edges.push_back((start + f64::from(k) * bit, level));
                last = level;
            }
        };
        set(0, false);
        for k in 0..framing.data {
            set(1 + k, data >> k & 1 != 0);
        }
        let mut stop = 1 + framing.data;
        if let Some(odd) = framing.parity {
            let ones = (data & ((1 << framing.data) - 1)).count_ones();
            set(stop, (ones % 2 == 1) != odd);
            stop += 1;
        }
        set(stop, true);
        self.settle(end, baud, read);
    }

    /// The line is known up to `known`, idle since the last frame: reads what it can.
    pub(super) fn settle(&mut self, known: f64, baud: f64, read: &mut Vec<(u8, f64)>) {
        self.known = self.known.max(known);
        let bit = 1.0 / baud;
        loop {
            while let Some(&(at, level)) = self.edges.front()
                && at <= self.free
            {
                self.level = level;
                self.edges.pop_front();
            }
            // The next falling edge.
            let mut before = self.level;
            let start = self.edges.iter().find_map(|&(at, level)| {
                let falls = before && !level;
                before = level;
                falls.then_some(at)
            });
            let Some(start) = start else {
                return;
            };
            if start + READ_BITS * bit > self.known {
                return;
            }
            if self.level_at(start + 0.5 * bit) {
                // Too short for a start bit.
                self.free = start + 0.5 * bit;
                continue;
            }
            let byte = (0..8).fold(0, |byte, k| {
                byte | u8::from(self.level_at(start + (1.5 + f64::from(k)) * bit)) << k
            });
            // (A low stop bit is a framing error, which the USB chips of the boards hand
            // on as a byte like any other.)
            self.free = start + READ_BITS * bit;
            read.push((byte, self.free));
        }
    }

    /// The line's level at `t`, at or after [`Listener::free`].
    fn level_at(&self, t: f64) -> bool {
        let passed = self.edges.partition_point(|&(at, _)| at <= t);
        match passed.checked_sub(1) {
            Some(k) => self.edges[k].1,
            None => self.level,
        }
    }
}

/// Whether a receiver at `baud` reads each bit of a frame of `framing` in that bit: the
/// frame is 8N1 (or has more stop bits), and the rates differ by no more than the middles
/// of its bits allow, about 5 %.
fn alike(framing: &Framing, baud: f64) -> bool {
    let rate = framing.baud / baud;
    framing.data == 8
        && framing.parity.is_none()
        && (0..10).all(|k| ((f64::from(k) + 0.5) * rate) as i32 == k)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framing(baud: f64) -> Framing {
        Framing {
            baud,
            data: 8,
            parity: None,
            half_stops: 2,
        }
    }

    /// What a monitor at `baud` reads of `bytes` sent back to back as `framing`, then an
    /// idle line.
    fn heard(framing: &Framing, baud: f64, bytes: &[u8]) -> Vec<u8> {
        let mut listener = Listener::default();
        let mut read = Vec::new();
        for (k, &b) in bytes.iter().enumerate() {
            let start = 1e-3 + k as f64 * framing.bits() / framing.baud;
            listener.frame((start, start), u16::from(b), framing, baud, &mut read);
        }
        listener.settle(f64::INFINITY, baud, &mut read);
        read.into_iter().map(|(b, _)| b).collect()
    }

    #[test]
    fn at_the_chips_baud_it_reads_what_was_sent() {
        let text = b"Hello world! \x00\xff\x55\xaa\n";
        for (chip, monitor) in [
            (115_200.0, 115_200.0),
            // An ATmega328P's 115200 at 16 MHz, 2.1 % fast, and its 57600.
            (117_647.0, 115_200.0),
            (58_824.0, 57_600.0),
            (9615.0, 9600.0),
            (9300.0, 9600.0),
        ] {
            assert_eq!(heard(&framing(chip), monitor, text), text, "{chip}");
        }
    }

    #[test]
    fn the_receiver_and_the_short_way_agree() {
        // The same frames, the listener kept busy from the first by a glitch, so that it
        // reads them all from the line's edges.
        let f = framing(117_647.0);
        let text: Vec<u8> = (0..=255).collect();
        let mut listener = Listener::default();
        listener.edges.extend([(0.0, false), (1e-9, true)]);
        let mut read = Vec::new();
        for (k, &b) in text.iter().enumerate() {
            let start = 1e-3 + k as f64 * f.bits() / f.baud;
            // (Not an empty queue: the edge after the glitch.)
            listener.edges.push_back((start - 1e-9, true));
            listener.frame((start, start), u16::from(b), &f, 115_200.0, &mut read);
        }
        listener.settle(f64::INFINITY, 115_200.0, &mut read);
        assert_eq!(read.iter().map(|r| r.0).collect::<Vec<_>>(), text);
    }

    #[test]
    fn at_another_baud_it_reads_garbage() {
        let text = b"blink 1\r\nblink 2\r\n";
        // 12 of the chip's bits in one of the monitor's: about a byte for each 12 sent.
        let slow = heard(&framing(115_200.0), 9600.0, text);
        assert!((1..=3).contains(&slow.len()), "{slow:?}");
        assert!(!slow.iter().any(|b| b.is_ascii_alphanumeric()), "{slow:?}");
        // The other way round, several bytes for each.
        let fast = heard(&framing(9600.0), 115_200.0, text);
        assert!(fast.len() > text.len(), "{fast:?}");
        // Three times the rate, by hand: the samples fall in the chip's bits 1, 4, 7, 10…
        // from a falling edge. 0x55 changes at each bit: every start bit is one bit low,
        // too short, and no byte is read.
        let three = framing(28_800.0);
        assert!(heard(&three, 9600.0, &[0x55]).is_empty());
        // 0x00 is low for nine: the start bit and two data bits; the other six are 1.
        assert_eq!(heard(&three, 9600.0, &[0x00]), [0xfc]);
    }

    #[test]
    fn another_shape_of_frame_reads_as_its_bits_fall() {
        // 7E1: the parity bit is the eighth data bit. 'C' has three ones: 1.
        let even = Framing {
            data: 7,
            parity: Some(false),
            ..framing(9600.0)
        };
        assert_eq!(heard(&even, 9600.0, b"AC"), [0x41, 0xc3]);
        // 8O2: the parity bit is read as the stop bit; the byte is right either way.
        let odd = Framing {
            parity: Some(true),
            half_stops: 4,
            ..framing(9600.0)
        };
        assert_eq!(heard(&odd, 9600.0, b"ABC"), b"ABC");
    }
}
