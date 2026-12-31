//! The devices beside the phone, for chips that look for some: a beacon, which only tells
//! that it is there, and a heart-rate sensor, laid out as the Bluetooth SIG's Heart Rate
//! Profile 1.0 and its service (0x180D) say.

use simf_core::BluetoothAddress;
use simf_mcu::Ticks;

use super::host::{ATT, Got, Host, LE_SIGNALS, SMP};
use crate::TICK_HZ;

/// How often they advertise, in units of 625 µs: 200 ms.
const INTERVAL: u16 = 320;

const FLAGS: [u8; 3] = [2, 1, 6];

fn advertise(host: &mut Host, now: Ticks, kind: u8, data: &[u8], name: &str) {
    let [low, high] = INTERVAL.to_le_bytes();
    let mut p = vec![low, high, low, high, kind, 1];
    p.extend([0; 7]);
    p.extend([7, 0]);
    host.command(now, 0x2006, &p);
    let padded = |parts: &[&[u8]]| {
        let mut all: Vec<u8> = parts.concat();
        all.insert(0, all.len() as u8);
        all.resize(32, 0);
        all
    };
    let mut named = vec![name.len() as u8 + 1, 9];
    named.extend(name.as_bytes());
    if kind == 0 {
        host.command(now, 0x2008, &padded(&[&FLAGS, data]));
        host.command(now, 0x2009, &padded(&[&named]));
    } else {
        host.command(now, 0x2008, &padded(&[&FLAGS, data, &named]));
    }
    host.command(now, 0x200A, &[1]);
}

/// The beacon.
#[derive(Debug, Clone)]
pub(super) struct Beacon {
    pub(super) host: Host,
}

pub(super) const BEACON: [u8; 6] = [0xC0, 0x53, 0x69, 0x6D, 0x46, 0x21];
pub(super) const SENSOR: [u8; 6] = [0xC0, 0x53, 0x69, 0x6D, 0x46, 0x22];
/// A public address of theirs, not used on the air: they are LE only.
const PUBLIC: [u8; 6] = [0x02, 0x53, 0x69, 0x6D, 0x46, 0x20];

impl Beacon {
    pub(super) fn new() -> Self {
        let mut host = Host::new(PUBLIC, BEACON);
        // Manufacturer data of 0xFFFF, the number for tests, then "SimF".
        let data = [7, 0xff, 0xff, 0xff, b'S', b'i', b'm', b'F'];
        advertise(&mut host, 0, 3, &data, "SimF beacon");
        Beacon { host }
    }

    pub(super) fn poll(&mut self, now: Ticks) {
        while self.host.take(now).is_some() {}
    }
}

/// A line of the sensor's table of attributes: its type, whether it can be read, and its
/// value; they have the handles 1, 2, ...
type Attribute = (u16, bool, Vec<u8>);

/// The handles used below.
const MEASUREMENT: u16 = 6;
const NEWS: u16 = 7;

fn table() -> Vec<Attribute> {
    let characteristic = |properties: u8, value: u16, uuid: u16| {
        let mut v = vec![properties];
        v.extend(value.to_le_bytes());
        v.extend(uuid.to_le_bytes());
        (0x2803, true, v)
    };
    vec![
        (0x2800, true, vec![0x00, 0x18]),
        characteristic(0x02, 3, 0x2A00),
        (0x2A00, true, b"SimF heart rate".to_vec()),
        (0x2800, true, vec![0x0D, 0x18]),
        characteristic(0x10, MEASUREMENT, 0x2A37),
        (0x2A37, false, Vec::new()),
        (0x2902, true, vec![0, 0]),
        characteristic(0x02, 9, 0x2A38),
        // Body Sensor Location: chest.
        (0x2A38, true, vec![1]),
    ]
}

/// The heart-rate sensor.
#[derive(Debug, Clone)]
pub(super) struct Sensor {
    pub(super) host: Host,
    link: Option<(u16, BluetoothAddress)>,
    table: Vec<Attribute>,
    /// Beats a minute, as set.
    pub(super) rate: u8,
    /// When it next tells its rate.
    next: Ticks,
}

impl Sensor {
    pub(super) fn new() -> Self {
        let mut sensor = Sensor {
            host: Host::new(PUBLIC, SENSOR),
            link: None,
            table: table(),
            rate: 72,
            next: 0,
        };
        sensor.start(0);
        sensor
    }

    fn start(&mut self, now: Ticks) {
        // The services it has: Heart Rate.
        advertise(
            &mut self.host,
            now,
            0,
            &[3, 3, 0x0D, 0x18],
            "SimF heart rate",
        );
    }

    pub(super) fn connected(&self) -> bool {
        self.link.is_some()
    }

    fn news(&self) -> bool {
        self.table[usize::from(NEWS) - 1].2[0] & 1 != 0
    }

    pub(super) fn next(&self) -> Option<Ticks> {
        (self.connected() && self.news()).then_some(self.next)
    }

    pub(super) fn poll(&mut self, now: Ticks) {
        while let Some(got) = self.host.take(now) {
            match got {
                Got::Event(0x3E, p) if p[..2] == [1, 0] => {
                    let bytes = std::array::from_fn(|k| p[11 - k]);
                    let peer = super::address(p[5], bytes);
                    self.link = Some((u16::from_le_bytes([p[2], p[3]]), peer));
                    self.next = now;
                }
                Got::Event(0x05, _) => {
                    self.link = None;
                    self.table = table();
                    self.start(now);
                }
                Got::Event(0x3E, p) if p[0] == 5 => {
                    // It has no key to encrypt with.
                    self.host.command(now, 0x201B, &p[1..3]);
                }
                // "Pairing Failed: Pairing Not Supported".
                Got::Data(handle, SMP, p) if p.first() == Some(&1) => {
                    self.host.send(now, handle, SMP, &[5, 5]);
                }
                Got::Data(handle, ATT, p) => {
                    if let Some(answer) = self.answer(&p) {
                        self.host.send(now, handle, ATT, &answer);
                    }
                }
                // Signals it does not know: "Command Reject".
                Got::Data(handle, LE_SIGNALS, p) if p.len() > 1 && p[0] != 1 => {
                    self.host
                        .send(now, handle, LE_SIGNALS, &[1, p[1], 2, 0, 0, 0]);
                }
                _ => {}
            }
        }
        if let (Some((handle, _)), true) = (self.link, self.news())
            && self.next <= now
        {
            // Every second (the service, 3.1: "typically"). Flags 0: a rate of one byte.
            self.next = now + TICK_HZ;
            let [low, high] = MEASUREMENT.to_le_bytes();
            let news = [0x1B, low, high, 0, self.rate];
            self.host.send(now, handle, ATT, &news);
        }
    }

    /// The answer to a request about its attributes.
    fn answer(&mut self, p: &[u8]) -> Option<Vec<u8>> {
        let word = |k: usize| p.get(k..k + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let op = *p.first()?;
        let error = |handle: u16, why: u8| {
            let [low, high] = handle.to_le_bytes();
            Some(vec![1, op, low, high, why])
        };
        // An attribute that is not there: "Attribute Not Found" for a search, "Invalid
        // Handle" for one.
        let (from, to) = (word(1).unwrap_or(0), word(3).unwrap_or(0));
        let near = (1u16..)
            .zip(&self.table)
            .filter(|(h, _)| (from..=to).contains(h));
        match op {
            // Its longest packet, the default's.
            0x02 => Some(vec![3, 23, 0]),
            0x04 => {
                let mut out = vec![5, 1];
                for (h, a) in near.take(5) {
                    out.extend(h.to_le_bytes());
                    out.extend(a.0.to_le_bytes());
                }
                if out.len() == 2 {
                    return error(from, 0x0A);
                }
                Some(out)
            }
            // By type value: a service by its UUID.
            0x06 => {
                let wanted = p.get(7..).unwrap_or(&[]);
                let mut out = vec![7];
                for (h, a) in near {
                    if a.0 == 0x2800 && a.2 == wanted {
                        out.extend(h.to_le_bytes());
                        out.extend(self.end_of(h).to_le_bytes());
                    }
                }
                if out.len() == 1 {
                    return error(from, 0x0A);
                }
                Some(out)
            }
            0x08 | 0x10 => {
                let kind = word(5)?;
                let mut out = vec![op + 1, 0];
                for (h, a) in near.filter(|(_, a)| a.0 == kind) {
                    let mut one = h.to_le_bytes().to_vec();
                    if op == 0x10 {
                        one.extend(self.end_of(h).to_le_bytes());
                    }
                    one.extend(&a.2);
                    // Those of one length, as many as a packet of 23 bytes has room for.
                    let full = out.len() + one.len() > 23;
                    if full || (out[1] != 0 && usize::from(out[1]) != one.len()) {
                        break;
                    }
                    out[1] = one.len() as u8;
                    out.extend(one);
                }
                if out.len() == 2 {
                    return error(from, 0x0A);
                }
                Some(out)
            }
            0x0A => match self.table.get(usize::from(from).wrapping_sub(1)) {
                Some((_, true, value)) => Some([&[0x0B], &value[..]].concat()),
                Some(_) => error(from, 0x02),
                None => error(from, 0x01),
            },
            0x12 | 0x52 => {
                let value = p.get(3..).unwrap_or(&[]);
                if from == NEWS && value.len() == 2 {
                    self.table[usize::from(NEWS) - 1].2 = value.to_vec();
                } else if op == 0x12 {
                    return error(from, 0x03);
                }
                (op == 0x12).then(|| vec![0x13])
            }
            // An indication's confirmation; other quiet commands.
            0x1E => None,
            _ if op & 0x40 != 0 => None,
            _ => error(0, 0x06),
        }
    }

    /// The last handle of the service at `start`.
    fn end_of(&self, start: u16) -> u16 {
        let next = self.table[usize::from(start)..]
            .iter()
            .position(|a| a.0 == 0x2800);
        next.map_or(0xffff, |k| start + k as u16)
    }
}
