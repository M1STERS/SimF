//! The bytes on a chip's serial lines, as events tell them.

/// A byte on one of the chip's serial lines, as an event tells it: `X1:chip UART0
/// sent 0x48 'H'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialEvent<'a> {
    /// Who: the event's words before the line (`X1:chip`), empty when nothing comes
    /// before.
    pub who: &'a str,
    /// The line's name.
    pub line: &'static str,
    /// Sent by the chip, or received by it.
    pub sent: bool,
    /// The byte.
    pub byte: u8,
}

impl<'a> SerialEvent<'a> {
    /// What the event `words` says, if it is of a byte on one of `lines`.
    pub fn read(words: &'a str, lines: &[&'static str]) -> Option<Self> {
        let on = |line: &'static str, sent: bool| -> Option<SerialEvent<'_>> {
            let what = format!("{line} {} 0x", if sent { "sent" } else { "received" });
            let (who, after) = match words.split_once(&format!(" {what}")) {
                Some(found) => found,
                None => ("", words.strip_prefix(what.as_str())?),
            };
            let digits = after.split(|c: char| !c.is_ascii_hexdigit()).next()?;
            if digits.len() != 2 {
                return None;
            }
            let byte = u8::from_str_radix(digits, 16).ok()?;
            Some(SerialEvent {
                who,
                line,
                sent,
                byte,
            })
        };
        lines
            .iter()
            .copied()
            .flat_map(|line| [(line, true), (line, false)])
            .find_map(|(line, sent)| on(line, sent))
    }
}
