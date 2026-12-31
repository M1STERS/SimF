//! What the phone asks of a Bluetooth LE device's attributes, and how it reads the answers
//! (Attribute Protocol and Generic Attribute Profile: Core Specification 5.0, Vol 3 Parts F
//! and G).

use std::fmt;

/// A UUID, the first byte written first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Uuid(pub [u8; 16]);

/// The base of the short ones (Vol 3 Part B 2.5.1).
const BASE: [u8; 16] = [
    0, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB,
];

impl Uuid {
    /// A short one: a number the Bluetooth SIG gives.
    pub fn short(n: u16) -> Self {
        let mut all = BASE;
        all[2..4].copy_from_slice(&n.to_be_bytes());
        Uuid(all)
    }

    /// Its number, if it is a short one.
    pub fn number(&self) -> Option<u16> {
        let n = u16::from_be_bytes([self.0[2], self.0[3]]);
        (*self == Uuid::short(n)).then_some(n)
    }

    /// As it travels, the last byte first: 2, 4 or 16 of them.
    pub(super) fn read(bytes: &[u8]) -> Option<Self> {
        let mut all = BASE;
        match bytes.len() {
            2 | 4 => {
                for (k, b) in bytes.iter().enumerate() {
                    all[3 - k] = *b;
                }
            }
            16 => {
                all.copy_from_slice(bytes);
                all.reverse();
            }
            _ => return None,
        }
        Some(Uuid(all))
    }

    /// What the Bluetooth SIG's list ("Assigned Numbers") calls it, of the ones programs
    /// use most.
    pub fn name(&self) -> Option<&'static str> {
        Some(match self.number()? {
            0x1800 => "Generic Access",
            0x1801 => "Generic Attribute",
            0x1802 => "Immediate Alert",
            0x1809 => "Health Thermometer",
            0x180A => "Device Information",
            0x180D => "Heart Rate",
            0x180F => "Battery",
            0x1812 => "Human Interface Device",
            0x181A => "Environmental Sensing",
            0x2A00 => "Device Name",
            0x2A01 => "Appearance",
            0x2A05 => "Service Changed",
            0x2A06 => "Alert Level",
            0x2A19 => "Battery Level",
            0x2A1C => "Temperature Measurement",
            0x2A24 => "Model Number String",
            0x2A25 => "Serial Number String",
            0x2A26 => "Firmware Revision String",
            0x2A29 => "Manufacturer Name String",
            0x2A37 => "Heart Rate Measurement",
            0x2A38 => "Body Sensor Location",
            0x2A6D => "Pressure",
            0x2A6E => "Temperature",
            0x2A6F => "Humidity",
            0x2AA6 => "Central Address Resolution",
            _ => return None,
        })
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(n) = self.number() {
            return write!(f, "{n:04X}");
        }
        for (k, b) in self.0.iter().enumerate() {
            if matches!(k, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// A characteristic's properties (Vol 3 Part G 3.3.1.1).
pub mod properties {
    /// It can be read.
    pub const READ: u8 = 0x02;
    /// It can be written, without an answer.
    pub const WRITE_QUIETLY: u8 = 0x04;
    /// It can be written.
    pub const WRITE: u8 = 0x08;
    /// It tells of new values.
    pub const NOTIFY: u8 = 0x10;
    /// The same, and waits for an answer.
    pub const INDICATE: u8 = 0x20;
}

/// A characteristic of a device the phone is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Characteristic {
    /// What it is.
    pub uuid: Uuid,
    /// Its value's handle.
    pub handle: u16,
    /// The last handle that can be its own.
    pub(super) end: u16,
    /// What can be done with it ([`properties`]).
    pub properties: u8,
    /// The handle of the descriptor that turns its news on.
    pub(super) news: Option<u16>,
    /// What the device says it is ("Characteristic User Description").
    pub description: Option<String>,
    /// Its value, once it was read or told.
    pub value: Option<Vec<u8>>,
    /// Whether its news are on.
    pub subscribed: bool,
    /// How many of them came.
    pub told: u64,
    /// Why the last thing asked of it was refused.
    pub refused: Option<String>,
}

/// A service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// What it is.
    pub uuid: Uuid,
    pub(super) start: u16,
    pub(super) end: u16,
    /// Its characteristics.
    pub characteristics: Vec<Characteristic>,
}

/// What the phone asks, one at a time (Vol 3 Part F 3.3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ask {
    Mtu(u16),
    /// Services from this handle on.
    Services(u16),
    /// Service `n`'s characteristics from this handle on.
    Characteristics(usize, u16),
    /// Descriptors between these handles.
    Descriptors(u16, u16),
    /// The description with this handle, of the characteristic of the other.
    Describe(u16, u16),
    /// The value of a handle, from this byte on.
    Read(u16, u16),
    Write(u16, Vec<u8>),
    /// A long value, from this byte on; its end.
    Prepare(u16, Vec<u8>, usize),
    Execute(u16),
    /// News of the characteristic on or off, by its descriptor.
    News(u16, u16, bool),
}

impl Ask {
    /// The packet.
    pub(super) fn packet(&self, properties: impl Fn(u16) -> u8, mtu: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let mut word = |n: u16| out.extend(n.to_le_bytes());
        match self {
            Ask::Mtu(n) => {
                word(*n);
                out.insert(0, 0x02);
            }
            Ask::Services(from) => {
                [*from, 0xffff, 0x2800].into_iter().for_each(&mut word);
                out.insert(0, 0x10);
            }
            Ask::Characteristics(_, from) => {
                // (The end is put in by the caller, who knows the service.)
                [*from, 0xffff, 0x2803].into_iter().for_each(&mut word);
                out.insert(0, 0x08);
            }
            Ask::Descriptors(from, to) => {
                [*from, *to].into_iter().for_each(&mut word);
                out.insert(0, 0x04);
            }
            Ask::Describe(handle, _) | Ask::Read(handle, 0) => {
                word(*handle);
                out.insert(0, 0x0A);
            }
            Ask::Read(handle, from) => {
                [*handle, *from].into_iter().for_each(&mut word);
                out.insert(0, 0x0C);
            }
            Ask::Write(handle, bytes) => {
                word(*handle);
                out.insert(0, 0x12);
                out.extend(bytes);
            }
            Ask::Prepare(handle, bytes, from) => {
                [*handle, *from as u16].into_iter().for_each(&mut word);
                out.insert(0, 0x16);
                let most = usize::from(mtu) - 5;
                out.extend(bytes.iter().skip(*from).take(most));
            }
            Ask::Execute(_) => out = vec![0x18, 1],
            Ask::News(handle, value, on) => {
                word(*handle);
                out.insert(0, 0x12);
                let bits: u16 = match (on, properties(*value) & properties::NOTIFY != 0) {
                    (false, _) => 0,
                    (true, true) => 1,
                    (true, false) => 2,
                };
                out.extend(bits.to_le_bytes());
            }
        }
        out
    }

    /// The characteristic whose value it is about.
    pub(super) fn value(&self) -> Option<u16> {
        match self {
            Ask::Read(h, _) | Ask::Write(h, _) | Ask::Prepare(h, ..) | Ask::Execute(h) => Some(*h),
            Ask::News(_, value, _) => Some(*value),
            _ => None,
        }
    }
}

/// An error's meaning (Vol 3 Part F 3.4.1.1).
pub(super) fn why(error: u8) -> String {
    match error {
        0x01 => "there is no such attribute".into(),
        0x02 => "it cannot be read".into(),
        0x03 => "it cannot be written".into(),
        0x05 => "it wants the phone paired".into(),
        0x06 => "the device does not know this request".into(),
        0x08 => "the device does not allow it".into(),
        0x0D => "the value has a wrong length".into(),
        0x0F => "it wants the connection encrypted".into(),
        0x11 => "the device has no room for it".into(),
        _ => format!("error 0x{error:02x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vol 3 Part B 2.5.1: "0x1234" stands for 00001234-0000-1000-8000-00805F9B34FB.
    #[test]
    fn short_uuids_stand_for_long_ones() {
        let battery = Uuid::read(&[0x0F, 0x18]).unwrap();
        assert_eq!(battery, Uuid::short(0x180F));
        assert_eq!(battery.to_string(), "180F");
        assert_eq!(battery.name(), Some("Battery"));
        let mut long = battery.0;
        long[0] = 0x12;
        assert_eq!(
            Uuid(long).to_string(),
            "1200180f-0000-1000-8000-00805f9b34fb"
        );
        long.reverse();
        assert_eq!(Uuid::read(&long).unwrap().number(), None);
        assert_eq!(Uuid::read(&[1, 2, 3]), None);
    }
}
