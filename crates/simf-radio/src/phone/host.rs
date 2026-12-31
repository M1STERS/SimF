//! The part of a Bluetooth host the phone and the devices around it share: commands to
//! SimF's controller, and L2CAP's packets over it.

use std::collections::BTreeMap;

use simf_mcu::Ticks;

use crate::bluetooth::{Controller, Kind, Up};

/// L2CAP's fixed channels of LE (Core Specification 5.0, Vol 3 Part A 2.1).
pub(super) const ATT: u16 = 4;
pub(super) const LE_SIGNALS: u16 = 5;
pub(super) const SMP: u16 = 6;

/// What a host gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Got {
    /// An event: its code and its parameters.
    Event(u8, Vec<u8>),
    /// A whole L2CAP packet of a connection: its channel and its data.
    Data(u16, u16, Vec<u8>),
}

#[derive(Debug, Clone)]
pub(super) struct Host {
    pub(super) controller: Controller,
    /// The packets not whole yet, by connection.
    parts: BTreeMap<u16, Vec<u8>>,
}

impl Host {
    /// A radio that is on, with an address of its own.
    pub(super) fn new(public: [u8; 6], random: [u8; 6]) -> Self {
        let mut controller = Controller::new(Kind::Esp32);
        controller.set_mac(public);
        controller.turn(0, true);
        let mut host = Host {
            controller,
            parts: BTreeMap::new(),
        };
        let mut turned = random;
        turned.reverse();
        host.command(0, 0x0C03, &[]);
        host.command(0, 0x0C01, &[0xff; 8]);
        // LE's events, without the longer form of "connected".
        host.command(0, 0x2001, &[0xff, 0x01, 0, 0, 0, 0, 0, 0]);
        host.command(0, 0x2005, &turned);
        host
    }

    pub(super) fn command(&mut self, now: Ticks, op: u16, parameters: &[u8]) {
        let [low, high] = op.to_le_bytes();
        let mut packet = vec![1, low, high, parameters.len() as u8];
        packet.extend(parameters);
        self.controller.host(now, &packet);
    }

    /// A packet for channel `channel` of connection `handle`.
    pub(super) fn send(&mut self, now: Ticks, handle: u16, channel: u16, data: &[u8]) {
        let mut whole = (data.len() as u16).to_le_bytes().to_vec();
        whole.extend(channel.to_le_bytes());
        whole.extend(data);
        self.send_whole(now, handle, &whole, 251);
    }

    /// The same, made already, in pieces of `most` bytes.
    pub(super) fn send_whole(&mut self, now: Ticks, handle: u16, whole: &[u8], most: usize) {
        for (k, piece) in whole.chunks(most).enumerate() {
            let head = handle | u16::from(k > 0) << 12;
            let mut packet = vec![2];
            packet.extend(head.to_le_bytes());
            packet.extend((piece.len() as u16).to_le_bytes());
            packet.extend(piece);
            self.controller.host(now, &packet);
        }
    }

    /// The next thing that came by `now`.
    pub(super) fn take(&mut self, now: Ticks) -> Option<Got> {
        self.controller.settle(now);
        // (The simulation's log is for the chips.)
        self.controller.take_said();
        loop {
            let Up::Packet(packet) = self.controller.take_first()? else {
                continue;
            };
            match packet.as_slice() {
                [4, code, _, rest @ ..] => {
                    if let (0x05, [_, low, high, _]) = (code, rest) {
                        self.parts.remove(&u16::from_le_bytes([*low, *high]));
                    }
                    return Some(Got::Event(*code, rest.to_vec()));
                }
                [2, low, high, _, _, data @ ..] => {
                    let head = u16::from_le_bytes([*low, *high]);
                    let handle = head & 0xfff;
                    let whole = self.parts.entry(handle).or_default();
                    if head >> 12 & 3 != 1 {
                        whole.clear();
                    }
                    whole.extend(data);
                    if let [low, high, c, d, data @ ..] = whole.as_slice()
                        && data.len() >= usize::from(u16::from_le_bytes([*low, *high]))
                    {
                        let got = Got::Data(handle, u16::from_le_bytes([*c, *d]), data.to_vec());
                        whole.clear();
                        return Some(got);
                    }
                }
                _ => {}
            }
        }
    }
}
