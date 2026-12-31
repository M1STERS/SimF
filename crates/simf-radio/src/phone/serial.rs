//! The phone's serial line over the older Bluetooth ("Serial Port Profile"): it asks the
//! device where its serial port is (SDP), and opens a channel to it (RFCOMM), both over
//! L2CAP. From the Core Specification 5.0, Vol 3 Parts A (L2CAP) and B (SDP), RFCOMM 1.2
//! and 3GPP TS 07.10, of which this is what a phone needs, for one port.

/// L2CAP's fixed channel for its own signals.
const SIGNALS: u16 = 1;
/// The protocols' numbers ("PSM").
const SDP: u16 = 1;
const RFCOMM: u16 = 3;
/// The phone's own channels.
const OWN: [u16; 2] = [0x0040, 0x0041];
/// The longest packets it takes, in bytes.
const MTU: u16 = 1000;
/// RFCOMM's longest frame of data.
const FRAME: u16 = 990;
/// How many frames the other may send before the phone gives it more, and what it gives.
const CREDITS: u8 = 7;

/// RFCOMM's kinds of frames (TS 07.10 5.2.1.3), with the poll bit.
const SABM: u8 = 0x3F;
const UA: u8 = 0x73;
const DM: u8 = 0x1F;
const DISC: u8 = 0x53;
const UIH: u8 = 0xEF;
/// UIH with the poll bit: a byte of credits comes first (RFCOMM 6.5.2).
const UIH_CREDITS: u8 = 0xFF;

/// The frame's check (TS 07.10 5.2.1.6, annex B): a CRC of 8 bits.
fn check(bytes: &[u8]) -> u8 {
    let mut crc = 0xFFu8;
    for b in bytes {
        crc ^= b;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xE0 } else { 0 };
        }
    }
    0xFF - crc
}

/// A frame of RFCOMM. The phone is the one that started: its commands have the C/R bit.
fn frame(channel: u8, command: bool, control: u8, credits: Option<u8>, data: &[u8]) -> Vec<u8> {
    let address = channel << 2 | u8::from(command) << 1 | 1;
    let mut out = vec![address, control];
    if data.len() < 128 {
        out.push((data.len() as u8) << 1 | 1);
    } else {
        out.extend(((data.len() as u16) << 1).to_le_bytes());
    }
    // For UIH the check leaves the length out.
    let checked = if control & !0x10 == UIH { 2 } else { 3 };
    let sum = check(&out[..checked.min(out.len())]);
    out.extend(credits);
    out.extend(data);
    out.push(sum);
    out
}

/// Where a line stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum At {
    /// The connection is not ready for it.
    #[default]
    Waiting,
    /// It asks where the port is.
    Looking,
    Opening,
    Open,
    Closed,
}

/// What came of what the device sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Came {
    /// The line is open.
    Open,
    Bytes(Vec<u8>),
    /// It cannot be, and why.
    Failed(&'static str),
    /// The device closed it.
    Closed,
}

/// An L2CAP channel.
#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    /// The other's number of it.
    other: u16,
    /// Whether each side's settings were taken.
    set: [bool; 2],
}

/// The line.
#[derive(Debug, Clone, Default)]
pub(super) struct Line {
    at: At,
    /// SDP's and RFCOMM's.
    channels: [Channel; 2],
    signal: u8,
    /// The port's RFCOMM channel, as the frames have it (twice the server's number).
    port: u8,
    /// The frames the phone may still send, and the other.
    credits: u32,
    given: u8,
    /// The longest data in a frame.
    longest: usize,
    /// What waits to be sent.
    waiting: Vec<u8>,
    /// Packets for L2CAP to send, whole.
    out: Vec<Vec<u8>>,
}

impl Line {
    /// Starts to look for the device's port.
    pub(super) fn start(&mut self) {
        if self.at == At::Waiting {
            self.at = At::Looking;
            self.connect(0);
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.at == At::Open
    }

    /// The packets to send.
    pub(super) fn take(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.out)
    }

    fn send(&mut self, channel: u16, data: &[u8]) {
        let mut out = (data.len() as u16).to_le_bytes().to_vec();
        out.extend(channel.to_le_bytes());
        out.extend(data);
        self.out.push(out);
    }

    fn signal(&mut self, code: u8, id: u8, words: &[u16], rest: &[u8]) {
        let mut out = vec![code, id];
        out.extend((2 * words.len() as u16 + rest.len() as u16).to_le_bytes());
        out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        out.extend(rest);
        self.send(SIGNALS, &out);
    }

    fn next_signal(&mut self) -> u8 {
        self.signal = self.signal % 0xff + 1;
        self.signal
    }

    /// Asks for channel `k`.
    fn connect(&mut self, k: usize) {
        let id = self.next_signal();
        self.signal(0x02, id, &[[SDP, RFCOMM][k], OWN[k]], &[]);
    }

    fn rfcomm(&mut self, data: &[u8]) {
        self.send(self.channels[1].other, data);
    }

    /// Sends bytes to the device, as its credits let them go.
    pub(super) fn write(&mut self, bytes: &[u8]) {
        self.waiting.extend(bytes);
        while self.at == At::Open && self.credits > 0 && !self.waiting.is_empty() {
            let n = self.waiting.len().min(self.longest);
            let part: Vec<u8> = self.waiting.drain(..n).collect();
            self.credits -= 1;
            let data = frame(self.port, true, UIH, None, &part);
            self.rfcomm(&data);
        }
    }

    /// Closes the line.
    pub(super) fn close(&mut self) {
        if self.at == At::Open {
            self.at = At::Closed;
            let bye = frame(self.port, true, DISC, None, &[]);
            self.rfcomm(&bye);
        }
    }

    /// An L2CAP packet of the device, whole: its channel and its data.
    pub(super) fn heard(&mut self, channel: u16, data: &[u8]) -> Vec<Came> {
        match channel {
            SIGNALS => self.signals(data),
            c if c == OWN[0] => self.found(data),
            c if c == OWN[1] => self.frames(data),
            _ => Vec::new(),
        }
    }

    fn signals(&mut self, mut data: &[u8]) -> Vec<Came> {
        let mut came = Vec::new();
        while let [code, id, low, high, rest @ ..] = data {
            let n = usize::from(u16::from_le_bytes([*low, *high])).min(rest.len());
            let (body, next) = rest.split_at(n);
            data = next;
            let word = |k: usize| match body.get(2 * k..2 * k + 2) {
                Some(b) => u16::from_le_bytes([b[0], b[1]]),
                None => 0,
            };
            let own = |channel: u16| OWN.iter().position(|o| *o == channel);
            match code {
                // Connection response: the other's channel, the phone's, the result.
                0x03 => {
                    let Some(k) = own(word(1)) else { continue };
                    match word(2) {
                        0 => {
                            self.channels[k].other = word(0);
                            let id = self.next_signal();
                            let [low, high] = MTU.to_le_bytes();
                            self.signal(0x04, id, &[word(0), 0], &[1, 2, low, high]);
                        }
                        // Pending.
                        1 => {}
                        _ => came.push(Came::Failed("it refused the connection")),
                    }
                }
                // Its settings are taken as they are.
                0x04 => {
                    if let Some(k) = own(word(0)) {
                        self.signal(0x05, *id, &[self.channels[k].other, 0, 0], &[]);
                        self.channels[k].set[0] = true;
                        self.ready(k);
                    }
                }
                0x05 => {
                    if let Some(k) = own(word(0)) {
                        self.channels[k].set[1] = true;
                        self.ready(k);
                    }
                }
                // It closes a channel.
                0x06 => {
                    let (at, other) = (word(0), word(1));
                    self.signal(0x07, *id, &[at, other], &[]);
                    if own(at) == Some(1) && self.at != At::Closed {
                        self.at = At::Closed;
                        came.push(Came::Closed);
                    }
                }
                0x08 => self.signal(0x09, *id, &[], body),
                // Information: no special features; the signals' channel.
                0x0A => match word(0) {
                    2 => self.signal(0x0B, *id, &[2, 0], &[0; 4]),
                    3 => self.signal(0x0B, *id, &[3, 0], &[2, 0, 0, 0, 0, 0, 0, 0]),
                    kind => self.signal(0x0B, *id, &[kind, 1], &[]),
                },
                // It asks for a channel: the phone has no service of its own (Vol 3 Part A
                // 4.3: "PSM not supported").
                0x02 => self.signal(0x03, *id, &[0, word(1), 2, 0], &[]),
                _ => {}
            }
        }
        came
    }

    /// Channel `k` may be used once both sides' settings are taken.
    fn ready(&mut self, k: usize) {
        if self.channels[k].set != [true; 2] {
            return;
        }
        if k == 0 && self.at == At::Looking {
            // Of the services with a serial port (0x1101), the protocols' list (4).
            let ask = [
                0x06, 0, 1, 0, 13, 0x35, 3, 0x19, 0x11, 0x01, 0xff, 0xff, 0x35, 3, 0x09, 0, 4, 0,
            ];
            self.send(self.channels[0].other, &ask);
        } else if k == 1 && self.at == At::Opening {
            self.rfcomm(&frame(0, true, SABM, None, &[]));
        }
    }

    /// SDP's answer.
    fn found(&mut self, data: &[u8]) -> Vec<Came> {
        if self.at != At::Looking {
            return Vec::new();
        }
        // The list has "RFCOMM" (UUID 0x0003) and its server's number, a byte.
        let place = data.windows(4).position(|w| w == [0x19, 0, 3, 0x08]);
        let Some(server) = place.and_then(|k| data.get(k + 4)) else {
            self.at = At::Closed;
            return vec![Came::Failed("it has no serial port")];
        };
        self.port = server << 1;
        self.at = At::Opening;
        let id = self.next_signal();
        self.signal(0x06, id, &[self.channels[0].other, OWN[0]], &[]);
        self.connect(1);
        Vec::new()
    }

    /// RFCOMM's frames.
    fn frames(&mut self, data: &[u8]) -> Vec<Came> {
        let [address, control, length, rest @ ..] = data else {
            return Vec::new();
        };
        let (n, body) = match (length & 1, rest) {
            (1, _) => (usize::from(length >> 1), rest),
            (_, [high, rest @ ..]) => {
                (usize::from(u16::from_le_bytes([*length, *high]) >> 1), rest)
            }
            _ => return Vec::new(),
        };
        let channel = address >> 2;
        let (credits, body) = match (*control, body) {
            (UIH_CREDITS, [credits, body @ ..]) if channel != 0 => (*credits, body),
            _ => (0, body),
        };
        let body = &body[..n.min(body.len())];
        match (control | 0x10, channel) {
            (UA, 0) => {
                // The port's settings: credits as the way to hold the other back.
                let [low, high] = FRAME.to_le_bytes();
                let settings = [0x83, 0x11, self.port, 0xF0, 0, 0, low, high, 0, CREDITS];
                self.given = CREDITS;
                self.rfcomm(&frame(0, true, UIH, None, &settings));
                Vec::new()
            }
            (UA, c) if c == self.port && self.at == At::Opening => {
                // "Modem Status": ready to send and to receive (5.4.6.3.7).
                let status = [0xE3, 0x05, self.port << 2 | 3, 0x8D];
                self.rfcomm(&frame(0, true, UIH, None, &status));
                self.at = At::Open;
                self.write(&[]);
                vec![Came::Open]
            }
            (DM, _) => {
                self.at = At::Closed;
                vec![Came::Failed("its serial port is taken")]
            }
            (DISC, c) => {
                self.rfcomm(&frame(c, false, UA, None, &[]));
                if self.at == At::Closed {
                    return Vec::new();
                }
                self.at = At::Closed;
                vec![Came::Closed]
            }
            (UIH_CREDITS, 0) => {
                self.settings(body);
                Vec::new()
            }
            (UIH_CREDITS, c) if c == self.port => {
                self.credits += u32::from(credits);
                self.write(&[]);
                if body.is_empty() {
                    return Vec::new();
                }
                self.given = self.given.saturating_sub(1);
                if self.given <= CREDITS / 2 {
                    let more = CREDITS - self.given;
                    self.given = CREDITS;
                    self.rfcomm(&frame(c, true, UIH_CREDITS, Some(more), &[]));
                }
                vec![Came::Bytes(body.to_vec())]
            }
            _ => Vec::new(),
        }
    }

    /// The other's messages about the ports.
    fn settings(&mut self, body: &[u8]) {
        let [kind, _, rest @ ..] = body else { return };
        match kind {
            // The port's settings as it takes them: the frames' length and its credits.
            0x81 if rest.len() >= 8 => {
                self.longest = usize::from(u16::from_le_bytes([rest[4], rest[5]])).max(1);
                self.credits = u32::from(rest[7] & 7);
                self.rfcomm(&frame(self.port, true, SABM, None, &[]));
            }
            // Its line's status, its speed, or something else asked: taken.
            _ if kind & 2 != 0 => {
                let mut answer = body.to_vec();
                answer[0] &= !2;
                self.rfcomm(&frame(0, true, UIH, None, &answer));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TS 07.10's check, over the frames that start every session (their bytes are in
    // RFCOMM's own examples and in every capture of one).
    #[test]
    fn a_frame_has_its_check() {
        assert_eq!(frame(0, true, SABM, None, &[]), [0x03, 0x3F, 0x01, 0x1C]);
        assert_eq!(frame(0, true, UA, None, &[]), [0x03, 0x73, 0x01, 0xD7]);
        // UIH's leaves the length out: the same whatever it carries.
        for data in [&[][..], &[0xE3, 0x05, 0x0B, 0x8D]] {
            assert_eq!(frame(0, true, UIH, None, data).last(), Some(&0x70));
        }
        // Annex B: over the whole frame with its check, the sum is 0xCF.
        for f in [
            frame(2, true, SABM, None, &[]),
            frame(9, false, DISC, None, &[]),
        ] {
            let mut crc = 0xFFu8;
            for b in f {
                crc ^= b;
                for _ in 0..8 {
                    crc = (crc >> 1) ^ if crc & 1 != 0 { 0xE0 } else { 0 };
                }
            }
            assert_eq!(crc, 0xCF);
        }
    }

    // RFCOMM 1.2, 6.5: a frame with data takes one credit, and none is sent without.
    #[test]
    fn data_waits_for_credits() {
        let mut line = Line {
            at: At::Open,
            port: 2,
            credits: 1,
            longest: 5,
            ..Line::default()
        };
        line.write(b"hello world!");
        assert_eq!(line.take().len(), 1);
        for (more, sent) in [(1, 1), (5, 1), (0, 0)] {
            line.frames(&frame(2, false, UIH_CREDITS, Some(more), &[]));
            assert_eq!(line.take().len(), sent, "{more}");
        }
        line.write(b"all");
        assert_eq!(line.take().len(), 1);
    }

    #[test]
    fn a_long_frame_has_its_length_in_two_bytes() {
        let f = frame(4, true, UIH, None, &[7; 300]);
        assert_eq!(f[..4], [0x13, 0xEF, 0x58, 0x02]);
        assert_eq!(f.len(), 305);
    }
}
