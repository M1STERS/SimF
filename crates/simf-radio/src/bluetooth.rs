//! SimF's Bluetooth controller: it takes the packets a program's host stack sends (HCI, as
//! Bluetooth Core Specification 5.0, Vol 2 Part E writes them), answers them, and meets the
//! other radios through [`BluetoothAir`].
//!
//! - **LE**: advertising, scanning, connecting from both sides, data, new connection
//!   times, encryption with the hosts' keys. Advertisements come at their interval plus the
//!   specification's random 0 to 10 ms; data waits for the connection's next event and takes
//!   its time on the air at 1 Mb/s (Vol 6 Part B 4.5).
//! - **The older Bluetooth** (BR/EDR, the ESP32's only): inquiry, names, connections,
//!   Secure Simple Pairing, data. No voice (SCO), no roles, no low-power modes.
//! - **Not here**: range, noise, lost packets; extended advertising, other speeds than
//!   1 Mb/s, resolving of private addresses, a connection's latency (the slower side here
//!   listens at every event), pairing with a PIN.
//! - **What a board answers**: the replies to the commands that only read, and the errors of
//!   wrong ones, are what an ESP32 (revision 3) with ESP-IDF v5.5's controller gave
//!   ([`Kind::Esp32`]'s values, and the tests below). The ESP32-C3's are taken from them,
//!   without the older Bluetooth and with version 5.0: no such board was asked.

use std::collections::VecDeque;

use simf_core::{BluetoothAddress, BluetoothAir, BluetoothKind, Pairing};
use simf_mcu::Ticks;

use crate::TICK_HZ;
use crate::aes;

const US: Ticks = TICK_HZ / 1_000_000;
const MS: Ticks = 1000 * US;
/// From a command to its answer: the middle of the 54 an ESP32 gave (1.1 to 1.8 ms, one 0.2).
const ANSWER: Ticks = 1500 * US;
/// The signal strength of all it hears, in dBm.
const RSSI: i8 = -50;
/// The older Bluetooth's slot.
const SLOT: Ticks = 625 * US;

/// The specification's error codes (Vol 2 Part D).
mod error {
    pub(super) const UNKNOWN_COMMAND: u8 = 0x01;
    pub(super) const UNKNOWN_CONNECTION: u8 = 0x02;
    pub(super) const PAGE_TIMEOUT: u8 = 0x04;
    pub(super) const AUTHENTICATION: u8 = 0x05;
    pub(super) const KEY_MISSING: u8 = 0x06;
    pub(super) const TIMEOUT: u8 = 0x08;
    pub(super) const EXISTS: u8 = 0x0B;
    pub(super) const DISALLOWED: u8 = 0x0C;
    pub(super) const ACCEPT_TIMEOUT: u8 = 0x10;
    pub(super) const INVALID: u8 = 0x12;
    pub(super) const LOCAL_END: u8 = 0x16;
    pub(super) const ADVERTISING_TIMEOUT: u8 = 0x3C;
    pub(super) const MIC: u8 = 0x3D;
    pub(super) const NOT_ESTABLISHED: u8 = 0x3E;
}

/// Which chip's controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Bluetooth 4.2, both kinds.
    Esp32,
    /// Bluetooth 5.0, LE only.
    Esp32c3,
}

/// What an ESP32's controller says of itself.
/// `Read Local Supported Commands`: its first 38 bytes, the others are 0.
const COMMANDS: [u8; 38] = [
    0xbf, 0xff, 0xff, 0x03, 0xcc, 0xff, 0xef, 0xff, 0x3f, 0xff, 0xfc, 0x1f, 0xf2, 0x0f, 0xe8, 0xfe,
    0x3f, 0xf7, 0x8f, 0xff, 0x1c, 0x00, 0x04, 0x00, 0x61, 0xf7, 0xff, 0xff, 0x7f, 0x38, 0xc0, 0xff,
    0x7f, 0xff, 0xff, 0x0f, 0x00, 0x00,
];
/// Of those, the ones that are not the older Bluetooth's only (Vol 2 Part E 6.27), without
/// the ones of LE SimF does not have on either: byte, and the bits kept.
const LE_ONLY: [(usize, u8); 14] = [
    (0, 0x20),
    (2, 0x80),
    (5, 0xC0),
    (10, 0xE0),
    (14, 0xA8),
    (15, 0x22),
    (22, 0x04),
    (25, 0xFF),
    (26, 0xFF),
    (27, 0xFF),
    (28, 0x07),
    (33, 0xC0),
    (34, 0x79),
    (35, 0x1F),
];
/// `Read Local Supported Features`, and its page 2.
const FEATURES: [u8; 8] = [0xbf, 0xee, 0xcd, 0xfe, 0xdb, 0xff, 0x7b, 0x87];
const FEATURES_2: [u8; 8] = [0x5f, 0x03, 0, 0, 0, 0, 0, 0];
/// `LE Read Local Supported Features`. Given for the other end of a connection too.
const LE_FEATURES: [u8; 8] = [0xff, 0, 0, 0, 0, 0, 0, 0];
/// `Read Local Version Information` after its status: HCI and LMP version, their
/// revisions, and Espressif's number as a maker.
const VERSION: [u8; 8] = [0x08, 0x0e, 0x03, 0x08, 0x60, 0x00, 0x0e, 0x03];
const VERSION_C3: [u8; 8] = [0x09, 0, 0, 0x09, 0x60, 0x00, 0, 0];
/// The data packets it holds for the host: LE's length and number, the older one's.
const LE_BUFFERS: (u16, u8) = (251, 10);
const BUFFERS: (u16, u16) = (1021, 9);
/// The longest packet of LE in bytes and in µs (`LE Read Maximum Data Length`).
const LONGEST: (u16, u16) = (251, 2120);

/// What waits for the driver to hand it to the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Up {
    /// A packet for the host, its kind first (UART transport's numbers, Vol 4 Part A 2).
    Packet(Vec<u8>),
    /// The controller can take another packet.
    Room,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Timed {
    Up(Up),
    /// An advertisement, of this start of the advertising.
    Advert(u32),
    /// What a connection had to say leaves.
    Sent(u16, Out),
    /// Nobody answered this connection attempt.
    Unanswered(BluetoothAddress),
    /// A connection whose other end is gone.
    Lost(u16, u8),
    /// The end of an inquiry.
    Inquired(u32),
    /// Nobody answered with a name.
    NoName(BluetoothAddress),
    /// The end of high duty cycle directed advertising, of this start.
    Tired(u32),
}

/// What leaves on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Out {
    Data {
        more: bool,
        bytes: Vec<u8>,
    },
    Say(BluetoothAir),
    /// The connection's end, for this reason.
    End(u8),
}

/// A connection.
#[derive(Debug, Clone)]
struct Link {
    handle: u16,
    peer: BluetoothAddress,
    own: BluetoothAddress,
    /// This side asked for it: LE's central.
    first: bool,
    /// LE's interval, latency and time-out.
    timing: [u16; 3],
    /// When its first event was.
    since: Ticks,
    /// Until when what was given to it is on the air.
    busy: Ticks,
    /// The longest packet, in bytes.
    longest: u16,
    encrypted: bool,
    /// What the other end asks to encrypt with, until the host gives its key.
    asked: Option<[u8; 16]>,
    /// The older Bluetooth's key, once both have it.
    key: Option<[u8; 16]>,
    /// The other end's proof of an older pairing, until the host gives its key.
    proof: Option<[u8; 16]>,
    ending: bool,
}

/// A pairing of the older Bluetooth under way.
#[derive(Debug, Clone)]
struct Meeting {
    peer: BluetoothAddress,
    /// This side asked for it.
    first: bool,
    /// The other's `Ask`: what it can show, what it needs.
    other: Option<(u8, u8)>,
    own: Option<(u8, u8)>,
    number: Option<(u32, [u8; 16])>,
    /// What each user said.
    own_word: Option<bool>,
    other_word: Option<bool>,
}

/// LE's advertising settings.
#[derive(Debug, Clone)]
struct Advertising {
    on: bool,
    /// How often it was started.
    start: u32,
    interval: u16,
    kind: u8,
    own: u8,
    to: BluetoothAddress,
    data: Vec<u8>,
    answer: Vec<u8>,
}

impl Default for Advertising {
    fn default() -> Self {
        Advertising {
            on: false,
            start: 0,
            // "Default: 0x0800 (1.28 s)", ADV_IND, public.
            interval: 0x0800,
            kind: 0,
            own: 0,
            to: address(0, [0; 6]),
            data: Vec::new(),
            answer: Vec::new(),
        }
    }
}

/// LE's scanning.
#[derive(Debug, Clone, Default)]
struct Scanning {
    on: bool,
    active: bool,
    own: u8,
    listed: bool,
    /// Told once of each device: the reports given.
    once: bool,
    told: Vec<(BluetoothAddress, u8)>,
}

/// An LE connection the host wants.
#[derive(Debug, Clone)]
struct Wanted {
    /// This one, or any of the list.
    peer: Option<BluetoothAddress>,
    own: BluetoothAddress,
    timing: [u16; 3],
    /// It was asked.
    asked: Option<BluetoothAddress>,
}

/// What a reset clears.
#[derive(Debug, Clone)]
struct State {
    mask: u64,
    mask_2: u64,
    le_mask: u64,
    random: [u8; 6],
    advertising: Advertising,
    scanning: Scanning,
    wanted: Option<Wanted>,
    list: Vec<BluetoothAddress>,
    links: Vec<Link>,
    /// The longest packets the host suggests for new connections, in bytes.
    suggested: u16,
    // The older Bluetooth's:
    /// Bit 0: it answers an inquiry; bit 1: it takes connections.
    visible: u8,
    class: [u8; 3],
    name: Vec<u8>,
    extended: Vec<u8>,
    inquiry_mode: u8,
    simple_pairing: bool,
    secure: bool,
    /// The host said it knows LE.
    le_host: bool,
    inquiry: Option<u32>,
    /// Asked to connect, or asking: until the answer.
    calling: Option<BluetoothAddress>,
    called: Vec<(BluetoothAddress, u32)>,
    naming: Option<BluetoothAddress>,
    meeting: Option<Meeting>,
}

impl Default for State {
    fn default() -> Self {
        State {
            // The defaults of `Set Event Mask` and `LE Set Event Mask`.
            mask: 0x1FFF_FFFF_FFFF,
            mask_2: 0,
            le_mask: 0x1F,
            random: [0; 6],
            advertising: Advertising::default(),
            scanning: Scanning::default(),
            wanted: None,
            list: Vec::new(),
            links: Vec::new(),
            suggested: 27,
            visible: 0,
            class: [0; 3],
            name: Vec::new(),
            extended: Vec::new(),
            inquiry_mode: 0,
            simple_pairing: false,
            secure: false,
            le_host: false,
            inquiry: None,
            calling: None,
            called: Vec::new(),
            naming: None,
            meeting: None,
        }
    }
}

/// A chip's Bluetooth controller.
#[derive(Debug, Clone)]
pub(crate) struct Controller {
    kind: Kind,
    /// Its address, the first byte written first.
    mac: [u8; 6],
    on: bool,
    state: State,
    /// Handles given so far: a connection's are not used again soon.
    handles: u16,
    starts: u32,
    /// Its random numbers.
    seed: u64,
    timed: Vec<(Ticks, Timed)>,
    ready: VecDeque<Up>,
    incoming: VecDeque<(Ticks, BluetoothAir)>,
    outgoing: Vec<(Ticks, BluetoothAir)>,
    /// What to say in the simulation's log.
    said: Vec<String>,
}

/// An LE address of the type a command gives (0 public, 1 random).
fn address(kind: u8, bytes: [u8; 6]) -> BluetoothAddress {
    BluetoothAddress {
        kind: if kind & 1 == 0 {
            BluetoothKind::Public
        } else {
            BluetoothKind::Random
        },
        bytes,
    }
}

fn classic(bytes: [u8; 6]) -> BluetoothAddress {
    BluetoothAddress {
        kind: BluetoothKind::Classic,
        bytes,
    }
}

/// An address as HCI sends it: its last byte first.
fn turned(bytes: &[u8]) -> [u8; 6] {
    std::array::from_fn(|k| bytes[5 - k])
}

fn kind_of(address: BluetoothAddress) -> u8 {
    u8::from(address.kind == BluetoothKind::Random)
}

pub(crate) fn words(address: BluetoothAddress) -> String {
    let hex: Vec<_> = address.bytes.iter().map(|b| format!("{b:02x}")).collect();
    hex.join(":")
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    std::array::from_fn(|k| bytes[at + k])
}

/// How long LE sends `n` bytes of data at 1 Mb/s and is answered: the packet (its preamble,
/// address, header and check: 14 bytes with 4 of encryption's), 150 µs, an empty packet and
/// 150 µs (Vol 6 Part B 2.1, 4.1).
fn on_air(n: usize) -> Ticks {
    (8 * (n as Ticks + 14) + 150 + 80 + 150) * US
}

/// How long the older Bluetooth sends `n` bytes and is answered: packets of five slots and
/// one, 1021 bytes in each (3-DH5, Vol 2 Part B 6.5.4), or shorter ones of the fewest slots.
fn slots(n: usize) -> Ticks {
    let odd = match n % 1021 {
        0 if n > 0 => 0,
        0..=83 => 2,
        84..=552 => 4,
        _ => 6,
    };
    (6 * (n / 1021) as Ticks + odd) * SLOT
}

/// The name in advertising data or an extended inquiry's answer (Core Specification
/// Supplement, Part A 1.2).
pub(crate) fn name_in(data: &[u8]) -> Option<String> {
    let mut rest = data;
    while let [n, tail @ ..] = rest {
        let n = usize::from(*n);
        let part = tail.get(..n)?;
        match part {
            [8 | 9, name @ ..] => return Some(String::from_utf8_lossy(name).into_owned()),
            _ if n == 0 => return None,
            _ => rest = &tail[n..],
        }
    }
    None
}

impl Controller {
    pub(crate) fn new(kind: Kind) -> Self {
        Controller {
            kind,
            mac: [0; 6],
            on: false,
            state: State::default(),
            handles: 0,
            starts: 0,
            seed: 0,
            timed: Vec::new(),
            ready: VecDeque::new(),
            incoming: VecDeque::new(),
            outgoing: Vec::new(),
            said: Vec::new(),
        }
    }

    /// The chip's own address: Bluetooth's is two more (ESP-IDF's guide, "MAC Address": base
    /// MAC, +2 to the last octet).
    pub(crate) fn set_mac(&mut self, base: [u8; 6]) {
        self.mac = base;
        self.mac[5] = base[5].wrapping_add(2);
    }

    /// The program turns it on or off.
    pub(crate) fn turn(&mut self, now: Ticks, on: bool) {
        self.settle(now);
        if self.on != on {
            self.said
                .push(format!("Bluetooth: {}", if on { "on" } else { "off" }));
        }
        self.clear(now);
        self.on = on;
        if on {
            let from = address(0, self.mac);
            self.tell(now, BluetoothAir::On { from });
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    /// All its state as after `HCI_Reset`: those connected to it notice it by their
    /// connection's time-out.
    fn clear(&mut self, now: Ticks) {
        for link in std::mem::take(&mut self.state.links) {
            self.tell(
                now,
                BluetoothAir::Disconnect {
                    from: link.own,
                    to: link.peer,
                    reason: error::TIMEOUT,
                },
            );
        }
        // What had not left never does; whom it was calling hears no more of it.
        self.outgoing.retain(|(at, _)| *at <= now);
        self.stop_wanting(now);
        self.stop_calling(now);
        self.state = State::default();
        self.timed.clear();
        self.ready.clear();
    }

    /// It no longer wants the LE connection its host asked for. Whether it did.
    fn stop_wanting(&mut self, now: Ticks) -> bool {
        let Some(wanted) = self.state.wanted.take() else {
            return false;
        };
        if let Some(peer) = wanted.asked {
            self.give_up(now, wanted.own, peer);
        }
        true
    }

    /// The same of the older Bluetooth's.
    fn stop_calling(&mut self, now: Ticks) {
        if let Some(peer) = self.state.calling.take() {
            self.give_up(now, classic(self.mac), peer);
        }
    }

    /// The connection asked of `to` is no longer wanted: if it is made meanwhile at the
    /// other end, it is lost there, by the connection's time-out.
    fn give_up(&mut self, now: Ticks, from: BluetoothAddress, to: BluetoothAddress) {
        self.timed.retain(|(_, w)| *w != Timed::Unanswered(to));
        self.outgoing
            .retain(|(_, a)| !matches!(a, BluetoothAir::Connect { to: t, .. } if *t == to));
        let reason = error::TIMEOUT;
        self.tell(now, BluetoothAir::Disconnect { from, to, reason });
    }

    /// A reset of the chip.
    pub(crate) fn power_off(&mut self, now: Ticks) {
        self.settle(now);
        self.clear(now);
        self.on = false;
        self.said.clear();
    }

    /// Another radio sent `air`, which arrives at `at`.
    pub(crate) fn receive(&mut self, at: Ticks, air: BluetoothAir) {
        let k = self.incoming.partition_point(|(t, _)| *t <= at);
        self.incoming.insert(k, (at, air));
    }

    /// What it sent up to `now`, taken.
    pub(crate) fn take(&mut self, now: Ticks) -> Vec<(Ticks, BluetoothAir)> {
        self.settle(now);
        let k = self.outgoing.partition_point(|(at, _)| *at <= now);
        self.outgoing.drain(..k).collect()
    }

    /// When what it sends next leaves.
    pub(crate) fn next_out(&self) -> Option<Ticks> {
        self.outgoing.first().map(|(at, _)| *at)
    }

    pub(crate) fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    pub(crate) fn take_first(&mut self) -> Option<Up> {
        self.ready.pop_front()
    }

    /// When it has something to do: now or before, if something waits.
    pub(crate) fn next(&self) -> Option<Ticks> {
        if !self.ready.is_empty() {
            return Some(0);
        }
        let own = self.timed.first().map(|(t, _)| *t);
        let given = self.incoming.front().map(|(t, _)| *t);
        own.into_iter().chain(given).min()
    }

    fn later(&mut self, at: Ticks, what: Timed) {
        let k = self.timed.partition_point(|(t, _)| *t <= at);
        self.timed.insert(k, (at, what));
    }

    fn tell(&mut self, at: Ticks, air: BluetoothAir) {
        let k = self.outgoing.partition_point(|(t, _)| *t <= at);
        self.outgoing.insert(k, (at, air));
    }

    /// Brings it up to `now`.
    pub(crate) fn settle(&mut self, now: Ticks) {
        loop {
            let own = self.timed.first().map(|(t, _)| *t);
            let given = self.incoming.front().map(|(t, _)| *t);
            let first = own.into_iter().chain(given).min();
            if first.is_none_or(|t| t > now) {
                return;
            }
            if own == first {
                let (at, what) = self.timed.remove(0);
                self.due(at, what);
            } else if let Some((at, air)) = self.incoming.pop_front()
                && self.on
            {
                self.hear(at, air);
            }
        }
    }

    fn random(&mut self) -> u64 {
        // SplitMix64, from the chip's address.
        self.seed = self.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mac = self.mac.iter().fold(0, |x, b| x << 8 | u64::from(*b));
        let mut z = self.seed ^ mac.rotate_left(16);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn random_key(&mut self) -> [u8; 16] {
        let (a, b) = (self.random().to_le_bytes(), self.random().to_le_bytes());
        std::array::from_fn(|k| if k < 8 { a[k] } else { b[k - 8] })
    }

    // Events for the host.

    /// An event for the host at `at`, if it wants such ones.
    fn event(&mut self, at: Ticks, code: u8, parameters: &[u8]) {
        let wanted = match code {
            // "Command Complete", "Command Status", "Number Of Completed Packets": always.
            0x0E | 0x0F | 0x13 => true,
            0x3E => {
                self.state.mask >> 61 & 1 != 0 && self.state.le_mask >> (parameters[0] - 1) & 1 != 0
            }
            0x40.. => self.state.mask_2 >> (code - 0x40) & 1 != 0,
            _ => self.state.mask >> (code - 1) & 1 != 0,
        };
        if wanted {
            let mut packet = vec![4, code, parameters.len() as u8];
            packet.extend(parameters);
            self.later(at, Timed::Up(Up::Packet(packet)));
        }
    }

    fn complete(&mut self, now: Ticks, command: u16, given: &[u8]) {
        let mut parameters = vec![5];
        parameters.extend(command.to_le_bytes());
        parameters.extend(given);
        self.event(now + ANSWER, 0x0E, &parameters);
    }

    fn status(&mut self, now: Ticks, command: u16, status: u8) {
        let [low, high] = command.to_le_bytes();
        self.event(now + ANSWER, 0x0F, &[status, 5, low, high]);
    }

    /// `kind`, the handle and what follows, after a status.
    fn about(&mut self, at: Ticks, code: u8, status: u8, handle: u16, rest: &[u8]) {
        let mut parameters = vec![status];
        parameters.extend(handle.to_le_bytes());
        parameters.extend(rest);
        self.event(at, code, &parameters);
    }

    /// The host's packet, its kind first.
    pub(crate) fn host(&mut self, now: Ticks, packet: &[u8]) {
        self.settle(now);
        if !self.on {
            return;
        }
        self.later(now, Timed::Up(Up::Room));
        match packet {
            [1, low, high, n, parameters @ ..] => {
                let n = usize::from(*n).min(parameters.len());
                self.command(now, u16::from_le_bytes([*low, *high]), &parameters[..n]);
            }
            [2, low, high, _, _, data @ ..] => {
                let head = u16::from_le_bytes([*low, *high]);
                self.data(now, head & 0xfff, head >> 12 & 3 == 1, data);
            }
            _ => {}
        }
    }

    fn link(&mut self, handle: u16) -> Option<&mut Link> {
        self.state.links.iter_mut().find(|l| l.handle == handle)
    }

    fn link_to(&mut self, peer: BluetoothAddress) -> Option<&mut Link> {
        self.state.links.iter_mut().find(|l| l.peer == peer)
    }

    /// The own address a command's type asks for.
    fn own(&self, kind: u8) -> BluetoothAddress {
        if kind & 1 == 0 {
            address(0, self.mac)
        } else {
            address(1, self.state.random)
        }
    }

    /// `n` bytes for the other end of a connection: they leave once what was before left,
    /// LE's from the next event on.
    fn data(&mut self, now: Ticks, handle: u16, more: bool, bytes: &[u8]) {
        let Some(link) = self.link(handle).filter(|l| !l.ending) else {
            return;
        };
        let classic = link.peer.kind == BluetoothKind::Classic;
        let (start, takes) = if classic {
            (now.max(link.busy), slots(bytes.len()))
        } else {
            let pieces = bytes.len().div_ceil(usize::from(link.longest)).max(1);
            let whole: Ticks = on_air(0) * pieces as Ticks + 8 * bytes.len() as Ticks * US;
            (link.start(now), whole)
        };
        let end = start + takes;
        link.busy = end;
        let out = Out::Data {
            more,
            bytes: bytes.to_vec(),
        };
        self.later(end, Timed::Sent(handle, out));
    }

    /// Says something to the other end of a connection, after what was before.
    fn say(&mut self, now: Ticks, handle: u16, out: Out) {
        let Some(link) = self.link(handle) else {
            return;
        };
        let end = if link.peer.kind == BluetoothKind::Classic {
            now.max(link.busy) + 2 * SLOT
        } else {
            link.start(now) + on_air(27)
        };
        link.busy = end;
        self.later(end, Timed::Sent(handle, out));
    }

    fn due(&mut self, at: Ticks, what: Timed) {
        match what {
            Timed::Up(up) => self.ready.push_back(up),
            Timed::Advert(start) => self.advertise(at, start),
            Timed::Sent(handle, out) => self.sent(at, handle, out),
            Timed::Tired(start) => {
                if self.state.advertising.on && self.state.advertising.start == start {
                    self.start_advertising(at, false);
                    self.le_connected(at, error::ADVERTISING_TIMEOUT, None);
                }
            }
            Timed::Unanswered(peer) => {
                let wanted = &self.state.wanted;
                if wanted.as_ref().is_some_and(|w| w.asked == Some(peer)) {
                    self.stop_wanting(at);
                    self.le_connected(at, error::NOT_ESTABLISHED, None);
                } else if self.state.calling == Some(peer) {
                    self.stop_calling(at);
                    self.classic_connected(at, error::PAGE_TIMEOUT, 0, peer);
                } else if let Some(k) = self.state.called.iter().position(|(c, _)| *c == peer) {
                    self.state.called.remove(k);
                    self.classic_connected(at, error::ACCEPT_TIMEOUT, 0, peer);
                }
            }
            Timed::Lost(handle, reason) => self.lost(at, handle, reason),
            Timed::Inquired(start) => {
                if self.state.inquiry.take_if(|s| *s == start).is_some() {
                    self.event(at, 0x01, &[0]);
                }
            }
            Timed::NoName(peer) => {
                if self.state.naming.take_if(|n| *n == peer).is_some() {
                    self.named(at, error::PAGE_TIMEOUT, peer, &[]);
                }
            }
        }
    }

    fn sent(&mut self, at: Ticks, handle: u16, out: Out) {
        let Some(link) = self.link(handle) else {
            return;
        };
        let (from, to) = (link.own, link.peer);
        match out {
            Out::Data { more, bytes } => {
                self.tell(
                    at,
                    BluetoothAir::Data {
                        from,
                        to,
                        more,
                        bytes,
                    },
                );
                // One packet of one connection.
                let [low, high] = handle.to_le_bytes();
                self.event(at, 0x13, &[1, low, high, 1, 0]);
            }
            Out::Say(air) => {
                if let BluetoothAir::Timing { timing, .. } = air {
                    self.timed_anew(at, handle, timing);
                }
                self.tell(at, air);
            }
            Out::End(reason) => {
                self.tell(at, BluetoothAir::Disconnect { from, to, reason });
                self.lost(at, handle, error::LOCAL_END);
            }
        }
    }

    /// New times of a connection.
    fn timed_anew(&mut self, at: Ticks, handle: u16, timing: [u16; 3]) {
        if let Some(link) = self.link(handle) {
            link.timing = timing;
            link.since = at;
            let mut rest = vec![0x03, 0];
            rest.extend(handle.to_le_bytes());
            rest.extend(timing.iter().flat_map(|t| t.to_le_bytes()));
            self.event(at, 0x3E, &rest);
        }
    }

    /// A connection is over.
    fn lost(&mut self, at: Ticks, handle: u16, reason: u8) {
        let Some(k) = self.state.links.iter().position(|l| l.handle == handle) else {
            return;
        };
        let link = self.state.links.remove(k);
        self.timed.retain(|(_, w)| match w {
            Timed::Sent(h, _) | Timed::Lost(h, _) => *h != handle,
            _ => true,
        });
        self.state.meeting.take_if(|m| m.peer == link.peer);
        self.said.push(format!(
            "Bluetooth: {} disconnected (reason 0x{reason:02x})",
            words(link.peer)
        ));
        self.about(at, 0x05, 0, handle, &[reason]);
    }

    fn new_link(
        &mut self,
        at: Ticks,
        own: BluetoothAddress,
        peer: BluetoothAddress,
        first: bool,
        timing: [u16; 3],
    ) -> u16 {
        // LE's handles from 0, the older one's from 0x80, as the ESP32's (assumed).
        let base = if peer.kind == BluetoothKind::Classic {
            0x80
        } else {
            0
        };
        let used = |h: u16| self.state.links.iter().any(|l| l.handle == h);
        let handle = (base..base + 16)
            .find(|h| !used(*h))
            .unwrap_or(base + 16 + self.handles);
        self.handles = self.handles.wrapping_add(1) & 0xff;
        self.state.links.push(Link {
            handle,
            peer,
            own,
            first,
            timing,
            // The first event comes 1.25 ms or more after the request (Vol 6 Part B 4.5.3).
            since: at + 1250 * US,
            busy: at,
            longest: 27,
            encrypted: false,
            asked: None,
            key: None,
            proof: None,
            ending: false,
        });
        self.said
            .push(format!("Bluetooth: {} connected", words(peer)));
        handle
    }

    // LE.

    fn advertise(&mut self, at: Ticks, start: u32) {
        let a = &self.state.advertising;
        if !a.on || a.start != start {
            return;
        }
        let air = BluetoothAir::Advert {
            from: self.own(a.own),
            connectable: matches!(a.kind, 0 | 1 | 4),
            scannable: matches!(a.kind, 0 | 2),
            to: matches!(a.kind, 1 | 4).then_some(a.to),
            data: a.data.clone(),
            answer: a.answer.clone(),
        };
        // High duty cycle directed advertising: "less than or equal to 3.75 ms".
        let interval = if a.kind == 1 {
            3750 * US
        } else {
            Ticks::from(a.interval) * SLOT
        };
        self.tell(at, air);
        let delay = self.random() % (10 * MS);
        self.later(at + interval + delay, Timed::Advert(start));
    }

    fn start_advertising(&mut self, now: Ticks, on: bool) {
        self.starts += 1;
        let start = self.starts;
        let a = &mut self.state.advertising;
        if a.on == on {
            return;
        }
        a.on = on;
        a.start = start;
        self.timed.retain(|(_, w)| !matches!(w, Timed::Advert(_)));
        let name = name_in(&a.data).or_else(|| name_in(&a.answer));
        self.said.push(match (on, name) {
            (true, Some(name)) => format!("Bluetooth: advertising as \"{name}\""),
            (true, None) => "Bluetooth: advertising".into(),
            (false, _) => "Bluetooth: not advertising".into(),
        });
        if on {
            self.later(now + ANSWER, Timed::Advert(start));
            // High duty cycle directed advertising ends after 1.28 s (Vol 6 Part B 4.4.2.4.3),
            // which the host learns by "Advertising Timeout".
            if self.state.advertising.kind == 1 {
                self.later(now + 1280 * MS, Timed::Tired(start));
            }
        }
    }

    /// "LE Connection Complete", or its longer form if the host wants that one.
    fn le_connected(&mut self, at: Ticks, status: u8, handle: Option<u16>) {
        let link = handle.and_then(|h| self.link(h)).cloned();
        let enhanced = self.state.le_mask >> 9 & 1 != 0;
        let mut p = vec![if enhanced { 0x0A } else { 0x01 }, status];
        match link {
            Some(l) => {
                p.extend(l.handle.to_le_bytes());
                p.push(u8::from(!l.first));
                p.push(kind_of(l.peer));
                p.extend(turned(&l.peer.bytes));
                if enhanced {
                    p.extend([0; 12]);
                }
                p.extend(l.timing.iter().flat_map(|t| t.to_le_bytes()));
                p.push(0);
            }
            None => p.resize(if enhanced { 31 } else { 19 }, 0),
        }
        self.event(at, 0x3E, &p);
    }

    fn le_reports(
        &mut self,
        at: Ticks,
        from: BluetoothAddress,
        event: u8,
        data: &[u8],
        again: Option<&[u8]>,
    ) {
        for (event, data) in [Some((event, data)), again.map(|d| (4, d))]
            .into_iter()
            .flatten()
        {
            let scan = &mut self.state.scanning;
            if scan.once {
                if scan.told.contains(&(from, event)) {
                    continue;
                }
                scan.told.push((from, event));
            }
            let data = &data[..data.len().min(31)];
            let mut p = vec![0x02, 1, event, kind_of(from)];
            p.extend(turned(&from.bytes));
            p.push(data.len() as u8);
            p.extend(data);
            p.push(RSSI as u8);
            self.event(at, 0x3E, &p);
        }
    }

    /// The host's `LE Create Connection`, or why not.
    fn want(&mut self, p: &[u8]) -> Result<(), u8> {
        if p.len() < 25 {
            return Err(error::INVALID);
        }
        if self.state.wanted.is_some() {
            return Err(error::DISALLOWED);
        }
        let peer = (p[4] == 0).then(|| address(p[5], turned(&p[6..12])));
        if peer.is_some_and(|peer| self.link_to(peer).is_some()) {
            return Err(error::EXISTS);
        }
        let timing = [u16_at(p, 15), u16_at(p, 17), u16_at(p, 19)];
        if !good(timing) {
            return Err(error::INVALID);
        }
        self.state.wanted = Some(Wanted {
            peer,
            own: self.own(p[12]),
            timing,
            asked: None,
        });
        Ok(())
    }

    /// Encrypts, or refuses to, once the host answered with its key.
    fn key_given(&mut self, now: Ticks, handle: u16, key: Option<[u8; 16]>) -> u8 {
        let Some(link) = self.link(handle) else {
            return error::UNKNOWN_CONNECTION;
        };
        let Some(asked) = link.asked.take() else {
            return error::DISALLOWED;
        };
        let (from, to) = (link.own, link.peer);
        let status = match key {
            None => error::KEY_MISSING,
            Some(key) if key == asked => 0,
            // The first encrypted packet would not check: both ends drop the connection.
            Some(_) => error::MIC,
        };
        self.say(
            now,
            handle,
            Out::Say(BluetoothAir::Encrypted { from, to, status }),
        );
        let at = self.link(handle).map_or(now, |l| l.busy);
        match status {
            0 => self.encrypted(at, handle),
            error::MIC => self.later(at, Timed::Lost(handle, error::MIC)),
            _ => {}
        }
        0
    }

    fn encrypted(&mut self, at: Ticks, handle: u16) {
        if let Some(link) = self.link(handle) {
            let again = std::mem::replace(&mut link.encrypted, true);
            if again {
                self.about(at, 0x30, 0, handle, &[]);
            } else {
                self.about(at, 0x08, 0, handle, &[1]);
            }
        }
    }

    // What the other radios sent.

    fn hear(&mut self, at: Ticks, air: BluetoothAir) {
        match air {
            BluetoothAir::On { .. } => {}
            BluetoothAir::Advert { .. } => self.hear_advert(at, &air),
            BluetoothAir::Connect {
                from,
                to,
                timing,
                class,
            } => self.hear_connect(at, from, to, timing, class),
            BluetoothAir::Connected { from, to, status } => {
                let wanted = self
                    .state
                    .wanted
                    .take_if(|w| w.asked == Some(from) && w.own == to);
                if let Some(w) = wanted {
                    self.timed.retain(|(_, w)| *w != Timed::Unanswered(from));
                    let handle = (status == 0).then(|| self.new_link(at, to, from, true, w.timing));
                    let status = if status == 0 {
                        0
                    } else {
                        error::NOT_ESTABLISHED
                    };
                    self.le_connected(at, status, handle);
                } else if self.state.calling.take_if(|c| *c == from).is_some() {
                    self.timed.retain(|(_, w)| *w != Timed::Unanswered(from));
                    let handle = match status {
                        0 => self.new_link(at, to, from, true, [0; 3]),
                        _ => 0,
                    };
                    self.classic_connected(at, status, handle, from);
                } else if status == 0
                    && [classic(self.mac), self.own(0), self.own(1)].contains(&to)
                    && self.link_to(from).is_none()
                {
                    // It has given up since: the other's connection is lost.
                    let (from, to, reason) = (to, from, error::TIMEOUT);
                    self.tell(at, BluetoothAir::Disconnect { from, to, reason });
                }
            }
            BluetoothAir::Data {
                from,
                to,
                more,
                bytes,
            } => {
                let Some(link) = self.link_to(from).filter(|l| l.own == to) else {
                    return;
                };
                let head = link.handle | if more { 1 } else { 2 } << 12;
                let mut packet = vec![2];
                packet.extend(head.to_le_bytes());
                packet.extend((bytes.len() as u16).to_le_bytes());
                packet.extend(bytes);
                self.later(at, Timed::Up(Up::Packet(packet)));
            }
            BluetoothAir::Timing { from, to, timing } => {
                if let Some(link) = self.link_to(from).filter(|l| l.own == to) {
                    let handle = link.handle;
                    self.timed_anew(at, handle, timing);
                }
            }
            BluetoothAir::Encrypt {
                from,
                to,
                random,
                diversifier,
                key,
            } => {
                let Some(link) = self.link_to(from).filter(|l| l.own == to) else {
                    return;
                };
                link.asked = Some(key);
                let handle = link.handle;
                if from.kind == BluetoothKind::Classic {
                    // The key both have already: no host is asked.
                    let own = link.key;
                    self.key_given(at, handle, own);
                    return;
                }
                let mut p = vec![0x05];
                p.extend(handle.to_le_bytes());
                p.extend(random);
                p.extend(diversifier.to_le_bytes());
                self.event(at, 0x3E, &p);
            }
            BluetoothAir::Encrypted { from, to, status } => {
                let Some(link) = self.link_to(from).filter(|l| l.own == to) else {
                    return;
                };
                let handle = link.handle;
                match status {
                    0 => self.encrypted(at, handle),
                    error::MIC => self.lost(at, handle, error::MIC),
                    _ => self.about(at, 0x08, status, handle, &[0]),
                }
            }
            BluetoothAir::Pair { from, to, step } => {
                if self.link_to(from).is_some_and(|l| l.own == to) {
                    self.hear_pairing(at, from, step);
                }
            }
            BluetoothAir::Disconnect { from, to, reason } => {
                let Some(link) = self.link_to(from).filter(|l| l.own == to) else {
                    return;
                };
                let handle = link.handle;
                // Gone without a word: the connection's time-out (20 s for the older
                // Bluetooth's, the default of its "Link Supervision Timeout").
                if reason == error::TIMEOUT {
                    let wait = match link.timing[2] {
                        0 => 20_000 * MS,
                        n => Ticks::from(n) * 10 * MS,
                    };
                    link.ending = true;
                    self.later(at + wait, Timed::Lost(handle, reason));
                } else {
                    self.lost(at, handle, reason);
                }
            }
            BluetoothAir::Inquiry { from } => {
                if self.kind == Kind::Esp32 && self.state.visible & 1 != 0 {
                    let class = self.class_word();
                    let extended = self.state.extended.clone();
                    let own = classic(self.mac);
                    // Within the inquiry's trains, at a time of its own (Vol 2 Part B 8.4.3:
                    // a random wait up to 1023 slots).
                    let wait = self.random() % (1023 * SLOT);
                    self.tell(
                        at + wait,
                        BluetoothAir::Here {
                            from: own,
                            to: from,
                            class,
                            extended,
                        },
                    );
                }
            }
            BluetoothAir::Here {
                from,
                to,
                class,
                extended,
            } => {
                if to == classic(self.mac) && self.state.inquiry.is_some() {
                    self.found(at, from, class, &extended);
                }
            }
            BluetoothAir::AskName { from, to } => {
                let linked = self.link_to(from).is_some();
                if to == classic(self.mac) && (linked || self.state.visible & 2 != 0) {
                    let name = self.state.name.clone();
                    // Over a connection, a packet each two slots with 14 bytes of the name
                    // (Vol 2 Part C 4.3.5, LMP_name_res).
                    let slots = if linked {
                        2 * name.len().div_ceil(14).max(1) as Ticks
                    } else {
                        10
                    };
                    self.tell(
                        at + slots * SLOT,
                        BluetoothAir::Name {
                            from: to,
                            to: from,
                            name,
                        },
                    );
                }
            }
            BluetoothAir::Name { from, to, name } => {
                if to == classic(self.mac) && self.state.naming.take_if(|n| *n == from).is_some() {
                    self.timed.retain(|(_, w)| *w != Timed::NoName(from));
                    self.named(at, 0, from, &name);
                }
            }
        }
    }

    /// An advertisement.
    fn hear_advert(&mut self, at: Ticks, air: &BluetoothAir) {
        let BluetoothAir::Advert {
            from,
            connectable,
            scannable,
            to,
            data,
            answer,
        } = air
        else {
            return;
        };
        let (from, connectable, scannable, to) = (*from, *connectable, *scannable, *to);
        let answer = answer.as_slice();
        let listed = self.state.list.contains(&from);
        if let Some(w) = &mut self.state.wanted
            && w.asked.is_none()
            && connectable
            && to.is_none_or(|to| to == w.own)
            && w.peer.map_or(listed, |peer| peer == from)
        {
            w.asked = Some(from);
            let air = BluetoothAir::Connect {
                from: w.own,
                to: from,
                timing: w.timing,
                class: 0,
            };
            // "Six connection intervals" without an answer (Vol 6 Part B 4.5.2).
            let wait = 6 * Ticks::from(w.timing[0]) * 1250 * US;
            self.tell(at, air);
            self.later(at + wait.max(20 * MS), Timed::Unanswered(from));
        }
        let scan = &self.state.scanning;
        if !scan.on || (scan.listed && !listed) {
            return;
        }
        if let Some(to) = to {
            if to == self.own(scan.own) {
                self.le_reports(at, from, 1, &[], None);
            }
            return;
        }
        let event = match (connectable, scannable) {
            (true, _) => 0,
            (_, true) => 2,
            _ => 3,
        };
        let answer = (scan.active && scannable).then_some(answer);
        self.le_reports(at, from, event, data, answer);
    }

    fn hear_connect(
        &mut self,
        at: Ticks,
        from: BluetoothAddress,
        to: BluetoothAddress,
        timing: [u16; 3],
        class: u32,
    ) {
        if to.kind == BluetoothKind::Classic {
            if to == classic(self.mac) && self.state.visible & 2 != 0 {
                self.state.called.push((from, class));
                let mut p = turned(&from.bytes).to_vec();
                p.extend(&class.to_le_bytes()[..3]);
                p.push(1);
                self.event(at, 0x04, &p);
                // "Connection Accept Timeout": 0x1FA0 slots, as the ESP32's.
                self.later(at + 0x1FA0 * SLOT, Timed::Unanswered(from));
            }
            return;
        }
        let a = &self.state.advertising;
        let takes = a.on && matches!(a.kind, 0 | 1 | 4) && self.own(a.own) == to;
        if !takes || (matches!(a.kind, 1 | 4) && a.to != from) || self.link_to(from).is_some() {
            return;
        }
        self.start_advertising(at, false);
        self.said.pop();
        let handle = self.new_link(at, to, from, false, timing);
        self.tell(
            at,
            BluetoothAir::Connected {
                from: to,
                to: from,
                status: 0,
            },
        );
        self.le_connected(at, 0, Some(handle));
    }

    // The older Bluetooth.

    fn class_word(&self) -> u32 {
        let [a, b, c] = self.state.class;
        u32::from_le_bytes([a, b, c, 0])
    }

    fn found(&mut self, at: Ticks, from: BluetoothAddress, class: u32, extended: &[u8]) {
        let class = &class.to_le_bytes()[..3];
        let mut p = vec![1];
        p.extend(turned(&from.bytes));
        // Page scan repetition mode R1, reserved.
        match self.state.inquiry_mode {
            0 => {
                p.extend([1, 0, 0]);
                p.extend(class);
                p.extend([0, 0]);
                self.event(at, 0x02, &p);
            }
            mode => {
                p.extend([1, 0]);
                p.extend(class);
                p.extend([0, 0]);
                p.push(RSSI as u8);
                if mode == 2 {
                    p.extend(extended);
                    p.resize(255, 0);
                }
                self.event(at, if mode == 2 { 0x2F } else { 0x22 }, &p);
            }
        }
    }

    fn named(&mut self, at: Ticks, status: u8, of: BluetoothAddress, name: &[u8]) {
        let mut p = vec![status];
        p.extend(turned(&of.bytes));
        p.extend(&name[..name.len().min(248)]);
        p.resize(255, 0);
        self.event(at, 0x07, &p);
    }

    fn classic_connected(&mut self, at: Ticks, status: u8, handle: u16, peer: BluetoothAddress) {
        let mut rest = turned(&peer.bytes).to_vec();
        // An ACL link, not encrypted.
        rest.extend([1, 0]);
        self.about(at, 0x03, status, handle, &rest);
    }

    /// An event about a device of the older Bluetooth: its address and `rest`.
    fn device(&mut self, at: Ticks, code: u8, peer: BluetoothAddress, rest: &[u8]) {
        let mut p = turned(&peer.bytes).to_vec();
        p.extend(rest);
        self.event(at, code, &p);
    }

    fn pair(&mut self, now: Ticks, peer: BluetoothAddress, step: Pairing) {
        if let Some(link) = self.link_to(peer) {
            let (handle, from) = (link.handle, link.own);
            let to = peer;
            self.say(now, handle, Out::Say(BluetoothAir::Pair { from, to, step }));
        }
    }

    fn hear_pairing(&mut self, at: Ticks, from: BluetoothAddress, step: Pairing) {
        match step {
            Pairing::Ask { io, needs } => {
                if !self.state.simple_pairing {
                    // A PIN would be needed, which SimF has not.
                    self.pair(at, from, Pairing::Confirm(false));
                    return;
                }
                self.state.meeting = Some(Meeting {
                    peer: from,
                    first: false,
                    other: Some((io, needs)),
                    own: None,
                    number: None,
                    own_word: None,
                    other_word: None,
                });
                self.device(at, 0x32, from, &[io, 0, needs]);
                self.device(at, 0x31, from, &[]);
            }
            Pairing::Answer { io, needs } => {
                let number = (self.random() % 1_000_000) as u32;
                let key = self.random_key();
                let Some(m) = self.meeting(from) else {
                    return;
                };
                m.other = Some((io, needs));
                m.number = Some((number, key));
                self.device(at, 0x32, from, &[io, 0, needs]);
                self.pair(at, from, Pairing::Number { number, key });
                self.device(at, 0x33, from, &number.to_le_bytes());
            }
            Pairing::Number { number, key } => {
                if let Some(m) = self.meeting(from) {
                    m.number = Some((number, key));
                    self.device(at, 0x33, from, &number.to_le_bytes());
                }
            }
            Pairing::Confirm(yes) => {
                if let Some(m) = self.meeting(from) {
                    m.other_word = Some(yes);
                    self.met(at);
                }
            }
            Pairing::Known { key } => {
                if let Some(link) = self.link_to(from) {
                    link.proof = Some(key);
                    self.device(at, 0x17, from, &[]);
                }
            }
            Pairing::Checked { status } => {
                if let Some(link) = self.link_to(from) {
                    let handle = link.handle;
                    if status != 0 {
                        link.key = None;
                    }
                    self.about(at, 0x06, status, handle, &[]);
                }
            }
        }
    }

    fn meeting(&mut self, with: BluetoothAddress) -> Option<&mut Meeting> {
        self.state.meeting.as_mut().filter(|m| m.peer == with)
    }

    /// The end of a pairing, once both users spoke or one refused.
    fn met(&mut self, at: Ticks) {
        let Some(m) = &self.state.meeting else {
            return;
        };
        let words = [m.own_word, m.other_word];
        let yes = words == [Some(true); 2];
        if !yes && !words.contains(&Some(false)) {
            return;
        }
        let Some(m) = self.state.meeting.take() else {
            return;
        };
        let status = if yes { 0 } else { error::AUTHENTICATION };
        let mut p = vec![status];
        p.extend(turned(&m.peer.bytes));
        self.event(at, 0x36, &p);
        let Some(link) = self.link_to(m.peer) else {
            return;
        };
        let handle = link.handle;
        if let (true, Some((_, key))) = (yes, m.number) {
            link.key = Some(key);
            // "Unauthenticated Combination Key" or "Authenticated", generated from P-192:
            // just works if a side can show or read nothing, or none asks for more.
            let able = |side: Option<(u8, u8)>| side.is_some_and(|(io, _)| io != 3);
            let asks = |side: Option<(u8, u8)>| side.is_some_and(|(_, needs)| needs & 1 != 0);
            let shown = able(m.own) && able(m.other) && (asks(m.own) || asks(m.other));
            let mut rest = key.to_vec();
            rest.push(if shown { 5 } else { 4 });
            self.device(at, 0x18, m.peer, &rest);
        }
        if m.first {
            self.about(at, 0x06, status, handle, &[]);
        }
    }

    // The commands.

    fn command(&mut self, now: Ticks, command: u16, p: &[u8]) {
        let both = self.kind == Kind::Esp32;
        // Commands of the older Bluetooth's groups, on a chip without it.
        let shared = matches!(
            command,
            0x0406 | 0x041D | 0x0C01 | 0x0C03 | 0x0C31 | 0x0C33 | 0x0C35 | 0x0C63 | 0x0C2D
        ) || command >> 10 == 4
            || command >> 10 == 8;
        // Too short a list of parameters: the ones left out are 0.
        let mut long = p.to_vec();
        long.resize(p.len().max(300), 0);
        let long = &long[..];
        if !both && !shared {
            self.complete(now, command, &[error::UNKNOWN_COMMAND]);
        } else if command >> 10 == 8 {
            self.le_command(now, command, p, long);
        } else {
            self.other_command(now, command, long);
        }
    }

    fn le_command(&mut self, now: Ticks, command: u16, given: &[u8], p: &[u8]) {
        let ok: &[u8] = &[0];
        let handle = u16_at(p, 0);
        let mut answer = vec![0];
        match command {
            0x2001 => self.state.le_mask = u64::from_le_bytes(array(p, 0)),
            0x2002 => {
                answer.extend(LE_BUFFERS.0.to_le_bytes());
                answer.push(LE_BUFFERS.1);
            }
            0x2003 => answer.extend(LE_FEATURES),
            0x2005 => self.state.random = turned(&p[..6]),
            0x2006 => {
                if self.state.advertising.on {
                    answer = vec![error::DISALLOWED];
                } else {
                    let a = &mut self.state.advertising;
                    a.interval = u16_at(p, 0).max(0x20);
                    a.kind = p[4];
                    a.own = p[5];
                    a.to = address(p[6], turned(&p[7..13]));
                }
            }
            0x2007 => answer.push(3),
            0x2008 | 0x2009 => {
                let data = p[1..1 + usize::from(p[0].min(31))].to_vec();
                let a = &mut self.state.advertising;
                if command == 0x2008 {
                    a.data = data;
                } else {
                    a.answer = data;
                }
            }
            0x200A => self.start_advertising(now, p[0] != 0),
            0x200B => {
                if self.state.scanning.on {
                    answer = vec![error::DISALLOWED];
                } else {
                    self.state.scanning.active = p[0] == 1;
                    self.state.scanning.own = p[5];
                    self.state.scanning.listed = p[6] & 1 != 0;
                }
            }
            0x200C => {
                let scan = &mut self.state.scanning;
                if p[0] != 0 && !scan.on {
                    self.said.push("Bluetooth: scanning".into());
                }
                scan.on = p[0] != 0;
                scan.once = p[1] != 0;
                scan.told.clear();
            }
            0x200D => {
                let bad = given.len() < 25;
                let status = if bad {
                    error::INVALID
                } else {
                    self.want(p).err().unwrap_or(0)
                };
                return self.status(now, command, status);
            }
            0x200E => match self.stop_wanting(now) {
                true => {
                    self.complete(now, command, ok);
                    return self.le_connected(now + 2 * ANSWER, error::UNKNOWN_CONNECTION, None);
                }
                false => answer = vec![error::DISALLOWED],
            },
            // The ESP32's list has 12 places.
            0x200F => answer.push(12),
            0x2010 => self.state.list.clear(),
            0x2011 | 0x2012 => {
                let who = address(p[0], turned(&p[1..7]));
                self.state.list.retain(|a| *a != who);
                if command == 0x2011 {
                    self.state.list.push(who);
                }
            }
            0x2013 => {
                let timing = [u16_at(p, 4), u16_at(p, 6), u16_at(p, 8)];
                let status = match self.link(handle) {
                    None => error::UNKNOWN_CONNECTION,
                    Some(_) if !good(timing) => error::INVALID,
                    Some(link) => {
                        let (from, to) = (link.own, link.peer);
                        // It holds from six events on (Vol 6 Part B 5.1.1).
                        let wait = 6 * Ticks::from(link.timing[0]) * 1250 * US;
                        link.busy = link.start(now) + wait;
                        let end = link.busy;
                        let air = BluetoothAir::Timing { from, to, timing };
                        self.later(end, Timed::Sent(handle, Out::Say(air)));
                        0
                    }
                };
                return self.status(now, command, status);
            }
            0x2014 => {}
            0x2015 => {
                answer = match self.link(handle) {
                    None => vec![error::UNKNOWN_CONNECTION],
                    Some(_) => vec![0],
                };
                answer.extend(handle.to_le_bytes());
                // All 37 channels.
                let map = if answer[0] == 0 { 0xff } else { 0 };
                answer.extend([map, map, map, map, map & 0x1f]);
            }
            0x2016 => {
                let there = self.link(handle).map(|l| (l.start(now), l.timing[0]));
                let unknown = error::UNKNOWN_CONNECTION;
                self.status(now, command, if there.is_some() { 0 } else { unknown });
                if let Some((start, interval)) = there {
                    let mut q = vec![0x04, 0];
                    q.extend(handle.to_le_bytes());
                    q.extend(LE_FEATURES);
                    self.event(start + Ticks::from(interval) * 1250 * US, 0x3E, &q);
                }
                return;
            }
            0x2017 => {
                // HCI sends both, and takes the answer, last byte first.
                let mut key = array::<16>(p, 0);
                let mut block = array::<16>(p, 16);
                key.reverse();
                block.reverse();
                let mut out = aes::encrypt(&key, &block);
                out.reverse();
                answer.extend(out);
            }
            0x2018 => answer.extend(self.random().to_le_bytes()),
            0x2019 => {
                let random = array(p, 2);
                let (diversifier, key) = (u16_at(p, 10), array(p, 12));
                let ends = self
                    .link(handle)
                    .filter(|l| l.first)
                    .map(|l| (l.own, l.peer));
                self.status(
                    now,
                    command,
                    if ends.is_some() {
                        0
                    } else {
                        error::UNKNOWN_CONNECTION
                    },
                );
                if let Some((from, to)) = ends {
                    let air = BluetoothAir::Encrypt {
                        from,
                        to,
                        random,
                        diversifier,
                        key,
                    };
                    self.say(now, handle, Out::Say(air));
                }
                return;
            }
            0x201A | 0x201B => {
                let key = (command == 0x201A).then(|| array(p, 2));
                answer = vec![self.key_given(now, handle, key)];
                answer.extend(handle.to_le_bytes());
            }
            0x201C => answer.extend([0xff, 0xff, 0xff, 0xff, 0xff, 3, 0, 0]),
            0x2022 => {
                let wanted = u16_at(p, 2).clamp(27, LONGEST.0);
                let there = match self.link(handle) {
                    Some(link) => {
                        let changed = link.longest != wanted;
                        link.longest = wanted;
                        let (start, interval) = (link.start(now), link.timing[0]);
                        Some((changed, start + Ticks::from(interval) * 1250 * US))
                    }
                    None => None,
                };
                answer = vec![if there.is_some() {
                    0
                } else {
                    error::UNKNOWN_CONNECTION
                }];
                answer.extend(handle.to_le_bytes());
                if let Some((true, at)) = there {
                    let time = (wanted + 14) * 8;
                    let mut q = vec![0x07];
                    q.extend(handle.to_le_bytes());
                    for v in [wanted, time, LONGEST.0, LONGEST.1] {
                        q.extend(v.to_le_bytes());
                    }
                    self.event(at, 0x3E, &q);
                }
            }
            0x2023 => {
                answer.extend(self.state.suggested.to_le_bytes());
                answer.extend(((self.state.suggested + 14) * 8).to_le_bytes());
            }
            0x2024 => self.state.suggested = u16_at(p, 0).clamp(27, LONGEST.0),
            // The list of devices with private addresses: kept by the host here, which
            // resolves them itself where the controller did not.
            0x2027..=0x2029 | 0x202D | 0x202E => {}
            0x202A => answer.push(3),
            0x202F => {
                for v in [LONGEST.0, LONGEST.1, LONGEST.0, LONGEST.1] {
                    answer.extend(v.to_le_bytes());
                }
            }
            // 1 Mb/s only.
            0x2030 if self.kind == Kind::Esp32c3 => {
                answer = vec![match self.link(handle) {
                    Some(_) => 0,
                    None => error::UNKNOWN_CONNECTION,
                }];
                answer.extend(handle.to_le_bytes());
                answer.extend([1, 1]);
            }
            0x2031 if self.kind == Kind::Esp32c3 => {}
            0x2032 if self.kind == Kind::Esp32c3 => {
                let there = self.link(handle).is_some();
                self.status(
                    now,
                    command,
                    if there { 0 } else { error::UNKNOWN_CONNECTION },
                );
                if there {
                    let mut q = vec![0x0C, 0];
                    q.extend(handle.to_le_bytes());
                    q.extend([1, 1]);
                    self.event(now + 2 * ANSWER, 0x3E, &q);
                }
                return;
            }
            _ => answer = vec![error::UNKNOWN_COMMAND],
        }
        self.complete(now, command, &answer);
    }

    fn other_command(&mut self, now: Ticks, command: u16, p: &[u8]) {
        let peer = classic(turned(&p[..6]));
        let handle = u16_at(p, 0) & 0xfff;
        let mut answer = vec![0];
        let with_address = |status: u8| {
            let mut a = vec![status];
            a.extend(&p[..6]);
            a
        };
        match command {
            // Link control.
            0x0401 => {
                self.starts += 1;
                let start = self.starts;
                self.state.inquiry = Some(start);
                self.status(now, command, 0);
                let from = classic(self.mac);
                self.tell(now + ANSWER, BluetoothAir::Inquiry { from });
                // Its length in units of 1.28 s.
                let end = now + Ticks::from(p[3].max(1)) * 1280 * MS;
                self.said
                    .push("Bluetooth: looking for devices (inquiry)".into());
                return self.later(end, Timed::Inquired(start));
            }
            0x0402 => {
                if self.state.inquiry.take().is_none() {
                    answer = vec![error::DISALLOWED];
                }
            }
            0x0405 => {
                let status = if self.link_to(peer).is_some() {
                    error::EXISTS
                } else if self.state.calling.is_some() {
                    error::DISALLOWED
                } else {
                    0
                };
                self.status(now, command, status);
                if status == 0 {
                    self.state.calling = Some(peer);
                    let air = BluetoothAir::Connect {
                        from: classic(self.mac),
                        to: peer,
                        timing: [0; 3],
                        class: self.class_word(),
                    };
                    // Paging takes from some slots to a page scan interval, 1.28 s; here 20
                    // slots. No answer: "Page Timeout", 5.12 s by default.
                    self.tell(now + 20 * SLOT, air);
                    self.later(now + 8192 * SLOT, Timed::Unanswered(peer));
                }
                return;
            }
            0x0406 => {
                let status = match self.link(handle) {
                    None => error::UNKNOWN_CONNECTION,
                    Some(link) => {
                        link.ending = true;
                        let reason = p[2];
                        self.say(now, handle, Out::End(reason));
                        0
                    }
                };
                return self.status(now, command, status);
            }
            // Create Connection Cancel (Vol 2 Part E 7.1.7).
            0x0408 => {
                if self.state.calling == Some(peer) {
                    self.stop_calling(now);
                    self.complete(now, command, &with_address(0));
                    let status = error::UNKNOWN_CONNECTION;
                    return self.classic_connected(now + 2 * ANSWER, status, 0, peer);
                }
                answer = with_address(match self.link_to(peer) {
                    Some(_) => error::EXISTS,
                    None => error::UNKNOWN_CONNECTION,
                });
            }
            0x0409 | 0x040A => {
                let k = self.state.called.iter().position(|(a, _)| *a == peer);
                self.status(
                    now,
                    command,
                    if k.is_some() {
                        0
                    } else {
                        error::UNKNOWN_CONNECTION
                    },
                );
                if let Some(k) = k {
                    self.state.called.remove(k);
                    self.timed.retain(|(_, w)| *w != Timed::Unanswered(peer));
                    let status = if command == 0x0409 { 0 } else { p[6] };
                    let at = now + ANSWER + 4 * SLOT;
                    let own = classic(self.mac);
                    self.tell(
                        at,
                        BluetoothAir::Connected {
                            from: own,
                            to: peer,
                            status,
                        },
                    );
                    let handle = match status {
                        0 => self.new_link(at, own, peer, false, [0; 3]),
                        _ => 0,
                    };
                    self.classic_connected(at, status, handle, peer);
                }
                return;
            }
            0x040B => {
                answer = with_address(0);
                let key = array(p, 6);
                self.complete(now, command, &answer);
                let Some(link) = self.link_to(peer) else {
                    return;
                };
                link.key = Some(key);
                let status = match link.proof.take() {
                    // This side asked: the other has to have the same.
                    None => return self.pair(now, peer, Pairing::Known { key }),
                    Some(proof) if proof == key => 0,
                    Some(_) => error::AUTHENTICATION,
                };
                return self.pair(now, peer, Pairing::Checked { status });
            }
            0x040C => {
                self.complete(now, command, &with_address(0));
                let Some(link) = self.link_to(peer) else {
                    return;
                };
                let handle = link.handle;
                if link.proof.take().is_some() {
                    let status = error::KEY_MISSING;
                    return self.pair(now, peer, Pairing::Checked { status });
                }
                if !self.state.simple_pairing {
                    self.said.push(
                        "Bluetooth: pairing with a PIN is not modeled: turn on Secure Simple \
                         Pairing"
                            .into(),
                    );
                    return self.about(now + 2 * ANSWER, 0x06, error::KEY_MISSING, handle, &[]);
                }
                self.state.meeting = Some(Meeting {
                    peer,
                    first: true,
                    other: None,
                    own: None,
                    number: None,
                    own_word: None,
                    other_word: None,
                });
                return self.device(now + 2 * ANSWER, 0x31, peer, &[]);
            }
            0x040D | 0x040E => answer = with_address(0),
            0x040F => {
                self.status(now, command, 0);
                return self.about(now + 2 * ANSWER, 0x1D, 0, handle, &p[2..4]);
            }
            0x0411 => {
                let there = self.link(handle).map(|l| l.peer);
                self.status(
                    now,
                    command,
                    if there.is_some() {
                        0
                    } else {
                        error::UNKNOWN_CONNECTION
                    },
                );
                if let Some(peer) = there {
                    self.device(now + 2 * ANSWER, 0x17, peer, &[]);
                }
                return;
            }
            0x0413 => {
                let link = self.link(handle).map(|l| (l.own, l.peer, l.key));
                let status = match link {
                    None => error::UNKNOWN_CONNECTION,
                    Some((_, _, None)) => error::KEY_MISSING,
                    Some(_) => 0,
                };
                self.status(now, command, status);
                if let Some((from, to, Some(key))) = link {
                    let air = BluetoothAir::Encrypt {
                        from,
                        to,
                        random: [0; 8],
                        diversifier: 0,
                        key,
                    };
                    self.say(now, handle, Out::Say(air));
                }
                return;
            }
            0x0419 => {
                self.status(now, command, 0);
                self.state.naming = Some(peer);
                let from = classic(self.mac);
                let to = peer;
                // With no connection to it, a page comes first.
                let slots = if self.link_to(peer).is_some() { 2 } else { 20 };
                self.tell(now + slots * SLOT, BluetoothAir::AskName { from, to });
                return self.later(now + 8192 * SLOT, Timed::NoName(peer));
            }
            0x041A => {
                self.state.naming = None;
                answer = with_address(0);
            }
            // Of the other end: as this one's.
            0x041B | 0x041C | 0x041D | 0x041F => {
                let link = self.link(handle).map(|l| l.busy.max(now));
                self.status(
                    now,
                    command,
                    if link.is_some() {
                        0
                    } else {
                        error::UNKNOWN_CONNECTION
                    },
                );
                if let Some(busy) = link {
                    let at = busy + 10 * SLOT;
                    match command {
                        0x041B => self.about(at, 0x0B, 0, handle, &FEATURES),
                        0x041C => {
                            let mut q = vec![p[2], 2];
                            q.extend(self.features(p[2]));
                            self.about(at, 0x23, 0, handle, &q);
                        }
                        0x041D => {
                            let v = self.version();
                            self.about(at, 0x0C, 0, handle, &[v[3], v[4], v[5], v[6], v[7]]);
                        }
                        _ => self.about(at, 0x1C, 0, handle, &[0, 0]),
                    }
                }
                return;
            }
            0x042B => {
                answer = with_address(0);
                self.complete(now, command, &answer);
                let (io, needs) = (p[6], p[8]);
                if let Some(m) = self.meeting(peer) {
                    m.own = Some((io, needs));
                    let step = if m.first {
                        Pairing::Ask { io, needs }
                    } else {
                        Pairing::Answer { io, needs }
                    };
                    self.pair(now, peer, step);
                }
                return;
            }
            0x042C | 0x042D | 0x0434 => {
                answer = with_address(0);
                self.complete(now, command, &answer);
                let yes = command == 0x042C;
                if let Some(m) = self.meeting(peer) {
                    m.own_word = Some(yes);
                    m.other_word = m.other_word.filter(|_| yes);
                    self.pair(now, peer, Pairing::Confirm(yes));
                    self.met(now + 2 * ANSWER);
                }
                return;
            }
            // Link policy: taken, without effect (no sniff, no roles).
            0x0803 | 0x0804 | 0x080B => return self.status(now, command, error::DISALLOWED),
            0x080D => answer.extend(handle.to_le_bytes()),
            0x080E => answer.extend([0, 0]),
            0x0811 => answer.extend(handle.to_le_bytes()),
            0x080F => {}
            // Controller and baseband.
            0x0C01 => self.state.mask = u64::from_le_bytes(array(p, 0)),
            0x0C63 => self.state.mask_2 = u64::from_le_bytes(array(p, 0)),
            0x0C03 => {
                // Quietly: the host starts anew.
                let room = std::mem::take(&mut self.ready);
                self.clear(now);
                self.ready = room.into_iter().filter(|u| *u == Up::Room).collect();
                self.later(now, Timed::Up(Up::Room));
            }
            0x0C13 => {
                self.state.name = p[..248].iter().copied().take_while(|b| *b != 0).collect();
            }
            0x0C14 => {
                let mut name = if self.state.name.is_empty() {
                    b"UNNAMED_BLUETOOTH_DEVICE".to_vec()
                } else {
                    self.state.name.clone()
                };
                name.resize(248, 0);
                answer.extend(name);
            }
            0x0C15 => answer.extend(0x1FA0u16.to_le_bytes()),
            0x0C19 => answer.push(self.state.visible),
            0x0C1A => {
                self.state.visible = p[0] & 3;
                let name = String::from_utf8_lossy(&self.state.name).into_owned();
                if p[0] & 1 != 0 && !name.is_empty() {
                    self.said
                        .push(format!("Bluetooth: others can find it as \"{name}\""));
                }
            }
            0x0C23 => answer.extend(self.state.class),
            0x0C24 => self.state.class = array(p, 0),
            0x0C44 => answer.push(self.state.inquiry_mode),
            0x0C45 => self.state.inquiry_mode = p[0],
            0x0C52 => {
                let end = p[1..241].iter().rposition(|b| *b != 0).map_or(0, |k| k + 1);
                self.state.extended = p[1..1 + end].to_vec();
            }
            0x0C55 => answer.push(self.state.simple_pairing.into()),
            0x0C56 => self.state.simple_pairing = p[0] != 0,
            0x0C58 => answer.push(3),
            0x0C6C => answer.extend([self.state.le_host.into(), 0]),
            0x0C6D => self.state.le_host = p[0] != 0,
            0x0C79 => answer.push(self.state.secure.into()),
            0x0C7A => self.state.secure = p[0] != 0,
            0x0C2D => {
                answer.extend(handle.to_le_bytes());
                answer.push(0);
            }
            0x0C36 | 0x0C37 => answer.extend(handle.to_le_bytes()),
            // What it takes and SimF has no use for: filters, times, stored keys, the
            // hosts' buffers, scan times and kinds, voice settings.
            0x0C05 | 0x0C12 | 0x0C16 | 0x0C18 | 0x0C1C | 0x0C1E | 0x0C20 | 0x0C26 | 0x0C31
            | 0x0C33 | 0x0C3A | 0x0C43 | 0x0C47 | 0x0C5B | 0x0C7C | 0x0C84 => {}
            // "Host Number Of Completed Packets": no answer.
            0x0C35 => return,
            // What it is.
            0x1001 => answer.extend(self.version()),
            0x1002 => answer.extend(self.commands()),
            0x1003 => answer.extend(self.features(0)),
            0x1004 => {
                answer.extend([p[0], 2]);
                answer.extend(self.features(p[0]));
            }
            0x1005 => {
                if self.kind == Kind::Esp32 {
                    answer.extend(BUFFERS.0.to_le_bytes());
                    answer.push(0xff);
                    answer.extend(BUFFERS.1.to_le_bytes());
                    answer.extend(4u16.to_le_bytes());
                } else {
                    // LE's are in its own command.
                    answer.extend([0; 7]);
                }
            }
            0x1009 => answer.extend(turned(&self.mac)),
            0x1405 => {
                answer.extend(handle.to_le_bytes());
                answer.push(RSSI as u8);
            }
            0x1408 => {
                answer.extend(handle.to_le_bytes());
                answer.push(16);
            }
            _ => answer = vec![error::UNKNOWN_COMMAND],
        }
        self.complete(now, command, &answer);
    }

    fn version(&self) -> [u8; 8] {
        match self.kind {
            Kind::Esp32 => VERSION,
            Kind::Esp32c3 => VERSION_C3,
        }
    }

    fn commands(&self) -> Vec<u8> {
        let mut all = vec![0; 64];
        all[..COMMANDS.len()].copy_from_slice(&COMMANDS);
        if self.kind == Kind::Esp32c3 {
            let ours = std::mem::replace(&mut all, vec![0; 64]);
            for (k, bits) in LE_ONLY {
                all[k] = ours[k] & bits;
            }
        }
        all
    }

    /// A page of the features.
    fn features(&self, page: u8) -> [u8; 8] {
        match (self.kind, page) {
            (Kind::Esp32, 0) => FEATURES,
            // What the host turned on: simple pairing, LE, secure connections.
            (Kind::Esp32, 1) => {
                let s = &self.state;
                let on =
                    u8::from(s.simple_pairing) | u8::from(s.le_host) << 1 | u8::from(s.secure) << 3;
                [on, 0, 0, 0, 0, 0, 0, 0]
            }
            (Kind::Esp32, 2) => FEATURES_2,
            // "BR/EDR Not Supported" and "LE Supported (Controller)".
            (Kind::Esp32c3, 0) => [0, 0, 0, 0, 0x60, 0, 0, 0],
            _ => [0; 8],
        }
    }
}

/// Whether an LE connection's times are within the specification's (Vol 2 Part E 7.8.12).
fn good([interval, latency, timeout]: [u16; 3]) -> bool {
    (6..=3200).contains(&interval)
        && latency < 500
        && (10..=3200).contains(&timeout)
        && u32::from(timeout) * 4 > (1 + u32::from(latency)) * u32::from(interval)
}

impl Link {
    /// When something given at `now` starts to leave: in the event under way, if it has not
    /// ended, or in the next one.
    fn start(&self, now: Ticks) -> Ticks {
        let interval = Ticks::from(self.timing[0]).max(6) * 1250 * US;
        let from = now.max(self.busy);
        let events = from.saturating_sub(self.since).div_ceil(interval);
        let next = self.since + events * interval;
        // Still sending: on in the same event, unless it is about to end.
        if self.busy > now && self.busy + on_air(251) < next {
            self.busy
        } else {
            next
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x24, 0x0a, 0xc4, 0x01, 0x02, 0x03];

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len() / 2)
            .map(|k| u8::from_str_radix(&text[2 * k..2 * k + 2], 16).unwrap())
            .collect()
    }

    fn command(op: u16, p: &[u8]) -> Vec<u8> {
        let mut packet = vec![1, op as u8, (op >> 8) as u8, p.len() as u8];
        packet.extend(p);
        packet
    }

    fn started(kind: Kind, last: u8) -> Controller {
        let mut c = Controller::new(kind);
        c.mac = MAC;
        c.mac[5] = last;
        c.turn(0, true);
        c
    }

    /// All it gave the host up to `until`, without the word that there is room.
    fn heard(c: &mut Controller, until: Ticks) -> Vec<Vec<u8>> {
        c.settle(until);
        std::iter::from_fn(|| c.take_first())
            .filter_map(|up| match up {
                Up::Packet(packet) => Some(packet),
                Up::Room => None,
            })
            .collect()
    }

    /// The answers of an ESP32 (revision 3, ESP-IDF v5.5's controller), read over its VHCI
    /// on 2026-12-31: in this order, from a fresh start.
    #[test]
    fn the_answers_are_a_boards() {
        const NAME: &str = "554e4e414d45445f424c5545544f4f54485f444556494345";
        let encrypt = "bf01fb9d4ef3bc36d874f5394138684c1302f1e0dfcebdac7968574635241302";
        let told: &[(u16, &str, &str)] = &[
            (0x0c03, "", "040e0405030c00"),
            (0x1001, "", "040e0c05011000080e030860000e03"),
            (0x1003, "", "040e0c05031000bfeecdfedbff7b87"),
            (0x1005, "", "040e0b05051000fd03ff09000400"),
            (0x1004, "00", "040e0e050410000002bfeecdfedbff7b87"),
            (0x1004, "01", "040e0e0504100001020000000000000000"),
            (0x1004, "02", "040e0e0504100002025f03000000000000"),
            (0x2002, "", "040e0705022000fb000a"),
            (0x2003, "", "040e0c05032000ff00000000000000"),
            (0x2007, "", "040e050507200003"),
            (0x200f, "", "040e05050f20000c"),
            (0x201c, "", "040e0c051c2000ffffffffff030000"),
            (0x2015, "0000", "040e0b0515200200000000000000"),
            (
                0x2017,
                encrypt,
                "040e140517200066c6c2278e3b8e053e7ea326521bad99",
            ),
            (0x2023, "", "040e08052320001b004801"),
            (0x202f, "", "040e0c052f2000fb004808fb004808"),
            (0x202a, "", "040e05052a200003"),
            (0x2030, "0000", "040e0405302001"),
            (0x2036, "", "040e0405362001"),
            (0x203a, "", "040e04053a2001"),
            (0x0c23, "", "040e0705230c00000000"),
            (0x0c19, "", "040e0505190c0000"),
            (0x0c44, "", "040e0505440c0000"),
            (0x0c55, "", "040e0505550c0000"),
            (0x0c58, "", "040e0505580c0003"),
            (0x0c6c, "", "040e06056c0c000000"),
            (0x0c79, "", "040e0505790c0000"),
            (0x080e, "", "040e06050e08000000"),
            (0x0c15, "", "040e0605150c00a01f"),
            (0x0406, "000013", "040f0402050604"),
            (0x2013, "0000060006000000640000000000", "040f0402051320"),
            (0x2016, "0000", "040f0402051620"),
            (0x2005, "0102030405c6", "040e0405052000"),
            (0x200a, "01", "040e04050a2000"),
            (0x200a, "01", "040e04050a2000"),
            (0x2006, "200020000000000000000000000700", "040e040506200c"),
            (0x200a, "00", "040e04050a2000"),
            (0x200a, "00", "040e04050a2000"),
            (0x2006, "100010000000000000000000000700", "040e0405062000"),
            (0x2006, "200020000300000000000000000700", "040e0405062000"),
            (0x200e, "", "040e04050e200c"),
            (0x200c, "0100", "040e04050c2000"),
            (0x200c, "0000", "040e04050c2000"),
            (0x3f77, "", "040e0405773f01"),
            (0x0c63, "0000000000000000", "040e0405630c00"),
            (0x2099, "", "040e0405992001"),
            (0x200d, "01", "040f0412050d20"),
        ];
        let mut c = started(Kind::Esp32, 3);
        let mut now = 0;
        for (op, parameters, answer) in told {
            c.host(now, &command(*op, &hex(parameters)));
            now += 5 * MS;
            assert_eq!(heard(&mut c, now), [hex(answer)], "{op:04x}");
        }
        c.host(now, &command(0x1002, &[]));
        let commands = &heard(&mut c, now + 5 * MS)[0];
        let start = "040e4405021000bfffff03ccffefff3ffffc1ff20fe8fe3ff78fff1c00040061f7ffff7f38c0ff7fffff0f";
        assert_eq!(commands[..43], hex(start));
        assert!(commands.len() == 71 && commands[43..].iter().all(|b| *b == 0));
        c.host(now + 5 * MS, &command(0x0c14, &[]));
        let name = &heard(&mut c, now + 9 * MS)[0];
        assert_eq!(name[..7], hex("040efc05140c00"));
        assert_eq!(name[7..31], hex(NAME));
        assert_eq!(name.len(), 7 + 248);
    }

    /// Radios near each other: what one sends, the others hear.
    pub(crate) struct Room {
        pub(crate) all: Vec<Controller>,
        pub(crate) now: Ticks,
        pub(crate) got: Vec<Vec<Vec<u8>>>,
    }

    impl Room {
        fn new(kinds: &[Kind]) -> Self {
            Room {
                all: (0u8..)
                    .zip(kinds)
                    .map(|(k, kind)| started(*kind, 4 * k + 2))
                    .collect(),
                now: 0,
                got: vec![Vec::new(); kinds.len()],
            }
        }

        fn run(&mut self, ms: u64) {
            for _ in 0..ms * 10 {
                self.step();
            }
        }

        fn step(&mut self) {
            self.now += 100 * US;
            for k in 0..self.all.len() {
                let sent = self.all[k].take(self.now);
                for (at, air) in sent {
                    for (j, other) in self.all.iter_mut().enumerate() {
                        if j != k {
                            other.receive(at + 100 * US, air.clone());
                        }
                    }
                }
            }
            for (c, got) in self.all.iter_mut().zip(&mut self.got) {
                got.extend(heard(c, self.now));
            }
        }

        fn ask(&mut self, who: usize, op: u16, parameters: &str) {
            self.all[who].host(self.now, &command(op, &hex(parameters)));
        }

        fn data(&mut self, who: usize, handle: u16, bytes: &[u8]) {
            let mut packet = vec![2];
            packet.extend(handle.to_le_bytes());
            packet.extend((bytes.len() as u16).to_le_bytes());
            packet.extend(bytes);
            self.all[who].host(self.now, &packet);
        }

        /// The events of a code (`3eXX` for LE's) `who` got, taken with all the rest.
        fn events(&mut self, who: usize, start: &str) -> Vec<Vec<u8>> {
            let start = hex(start);
            std::mem::take(&mut self.got[who])
                .into_iter()
                .filter(|p| {
                    p[0] == 4 && p[1] == start[0] && start.get(1).is_none_or(|s| p[3] == *s)
                })
                .collect()
        }
    }

    // Two chips: the first advertises as "lamp" every 100 ms, the second scans.
    fn lamp() -> Room {
        let mut room = Room::new(&[Kind::Esp32, Kind::Esp32c3]);
        for who in 0..2 {
            room.ask(who, 0x0c01, "ffffffffffffff3f");
        }
        room.ask(0, 0x2006, "a000a0000000000000000000000700");
        room.ask(0, 0x2008, "0902010605096c616d70");
        room.ask(0, 0x2009, "040303 0f18".replace(' ', "").as_str());
        room.ask(0, 0x200a, "01");
        room
    }

    // Core Specification 5.0, Vol 2 Part E 7.7.65.2: subevent 2, one report, its kind
    // (0: connectable, 4: a scan's answer), the address last byte first, data, RSSI.
    #[test]
    fn a_scan_hears_an_advertisement_and_its_answer() {
        let mut room = lamp();
        room.ask(1, 0x200b, "01100010000000");
        room.ask(1, 0x200c, "0100");
        room.run(1000);
        let reports = room.events(1, "3e02");
        let first = hex("043e15020100000201c40a24 0902010605096c616d70 ce"
            .replace(' ', "")
            .as_str());
        // The address of `Room`'s first: MAC with 2 as its last byte.
        let first = [&first[..7], &hex("020201c40a24")[..], &first[12..]].concat();
        assert_eq!(reports[0], first);
        assert_eq!(reports[1][5], 4, "the answer to an active scan");
        assert_eq!(
            reports[1][13..],
            hex("040303 0f18ce".replace(' ', "").as_str())
        );
        // Every 100 ms plus 0 to 10 ms: 9 or 10 in a second, two reports each.
        assert!((18..=20).contains(&reports.len()), "{}", reports.len());

        // Told once of each.
        room.ask(1, 0x200c, "0101");
        room.run(1000);
        assert_eq!(room.events(1, "3e02").len(), 2);
        // Off: nothing more.
        room.ask(1, 0x200c, "0000");
        room.run(300);
        assert_eq!(room.events(1, "3e02").len(), 0);
    }

    /// `lamp`, connected at 30 ms: both handles are 0.
    fn connected() -> Room {
        let mut room = lamp();
        room.ask(
            1,
            0x200d,
            "1000100000000201020304050000180018000000640000000000"
                .replacen("0201020304 05", "", 1)
                .as_str(),
        );
        room.run(5);
        room.got[1].clear();
        room.ask(1, 0x200e, "");
        room.run(5);
        room.got[1].clear();
        room.ask(
            1,
            0x200d,
            "10001000 00 00 020201c40a24 00 1800 1800 0000 6400 0000 0000"
                .replace(' ', "")
                .as_str(),
        );
        room.run(150);
        room
    }

    // 7.7.65.1: status, handle, role (0 central), the peer, interval, latency, time-out.
    #[test]
    fn a_connection_tells_both_and_carries_data() {
        let mut room = connected();
        let one = room.events(1, "3e01");
        assert_eq!(
            one,
            [hex("043e13010000000000020201c40a24180000006400 00"
                .replace(' ', "")
                .as_str())]
        );
        let other = room.events(0, "3e01");
        assert_eq!(other, [hex("043e13010000000100060201c40a2418000000640000")]);

        // It does not advertise any more: "LE Set Advertise Enable" may come again.
        room.data(1, 0, b"on");
        let sent = room.now;
        room.run(60);
        assert_eq!(
            room.got[0],
            [hex("0200200200")
                .into_iter()
                .chain(*b"on")
                .collect::<Vec<_>>()]
        );
        assert_eq!(
            room.events(1, "13"),
            [hex("04130501000001 00".replace(' ', "").as_str())]
        );
        assert!(room.now - sent == 60 * MS);

        // One packet an interval at the most waits: data given at once leaves at once after
        // the event's start, 240 bytes in pieces of 27 in 9 packets.
        room.got[0].clear();
        room.data(0, 0, &[7; 240]);
        room.run(60);
        let whole = room.got[1].iter().filter(|p| p[0] == 2).count();
        assert_eq!(whole, 1);

        room.got[0].clear();
        room.got[1].clear();
        room.ask(1, 0x0406, "000013");
        room.run(100);
        // 7.7.5: "Remote User Terminated Connection", and by this one's own host.
        assert_eq!(room.events(0, "05"), [hex("04050400000013")]);
        assert_eq!(room.events(1, "05"), [hex("04050400000016")]);
    }

    #[test]
    fn a_connection_to_nobody_goes_on_until_it_is_cancelled() {
        let mut room = Room::new(&[Kind::Esp32c3]);
        room.ask(0, 0x0c01, "ffffffffffffff3f");
        let p = "100010000000aabbccddeeff00180018000000640000000000";
        room.ask(0, 0x200d, p);
        room.run(3000);
        assert_eq!(room.events(0, "3e01").len(), 0);
        room.ask(0, 0x200d, p);
        room.run(5);
        assert_eq!(room.events(0, "0f"), [hex("040f040c050d20")]);
        room.ask(0, 0x200e, "");
        room.run(5);
        // "Unknown Connection Identifier" (7.8.13).
        let told = room.events(0, "3e01");
        assert_eq!((told.len(), told[0][4]), (1, 0x02));
    }

    // The peripheral's host is asked for the key by the number both were given.
    #[test]
    fn both_ends_need_the_same_key_to_encrypt() {
        let key = "000102030405060708090a0b0c0d0e0f";
        for (answer, reason) in [(key, 0), ("ff0102030405060708090a0b0c0d0e0f", 0x3d)] {
            let mut room = connected();
            room.got.iter_mut().for_each(Vec::clear);
            room.ask(1, 0x2019, &format!("00000807060504030201cdab{key}"));
            room.run(100);
            let asked = room.events(0, "3e05");
            assert_eq!(asked, [hex("043e0d0500000807060504030201cdab")]);
            room.ask(0, 0x201a, &format!("0000{answer}"));
            room.run(100);
            for (who, got) in room.got.iter_mut().enumerate() {
                let all = std::mem::take(got);
                let on = all
                    .iter()
                    .filter(|p| **p == hex("0408040000 0001".replace(' ', "").as_str()));
                assert_eq!(on.count(), usize::from(reason == 0), "{who}");
                // "Connection Terminated due to MIC Failure".
                let over = all.iter().find(|p| p[1] == 5).map(|p| p[6]);
                assert_eq!(over, (reason != 0).then_some(reason), "{who}");
            }
        }
    }

    #[test]
    fn a_missing_key_is_told_and_the_connection_stays() {
        let mut room = connected();
        room.ask(1, 0x2019, &"0".repeat(56));
        room.run(100);
        room.ask(0, 0x201b, "0000");
        room.run(100);
        assert_eq!(room.events(1, "08"), [hex("04080406000000")]);
        room.data(1, 0, b"x");
        room.run(60);
        assert!(room.got[0].iter().any(|p| p[0] == 2));
    }

    #[test]
    fn one_switched_off_is_missed_after_the_time_out() {
        let mut room = connected();
        room.got[1].clear();
        let now = room.now;
        room.all[0].turn(now, false);
        // 0x64 x 10 ms.
        room.run(990);
        assert_eq!(room.events(1, "05").len(), 0);
        room.run(20);
        assert_eq!(room.events(1, "05"), [hex("04050400000008")]);
    }

    #[test]
    fn new_times_hold_for_both() {
        let mut room = connected();
        room.got.iter_mut().for_each(Vec::clear);
        room.ask(1, 0x2013, "0000060006000000c80000000000");
        room.run(300);
        for who in 0..2 {
            let told = room.events(who, "3e03");
            assert_eq!(
                told,
                [hex("043e0a030000000600 0000c800".replace(' ', "").as_str())],
                "{who}"
            );
        }
    }

    // The older Bluetooth: found, asked for its name, connected, paired, encrypted.
    #[test]
    fn two_of_the_older_kind_find_pair_and_encrypt() {
        let mut room = Room::new(&[Kind::Esp32, Kind::Esp32]);
        let lamp = "020201c40a24";
        for who in 0..2 {
            room.ask(who, 0x0c01, "ffffffffffffff3f");
            room.ask(who, 0x0c56, "01");
        }
        room.ask(0, 0x0c13, "6c616d70");
        room.ask(0, 0x0c24, "14051f");
        room.run(1);
        room.ask(1, 0x0401, "338b9e0400");
        room.run(100);
        room.ask(0, 0x0c1a, "03");
        room.run(6000);
        // Nothing found: it was not to be found when it was asked. The inquiry's end.
        assert_eq!(room.got[1].last(), Some(&hex("04010100")));
        room.got[1].clear();
        room.ask(1, 0x0401, "338b9e0400");
        room.run(6000);
        let found = room.events(1, "02");
        assert_eq!(found, [hex(&format!("04020f01{lamp}01000014051f0000"))]);

        room.ask(1, 0x0419, &format!("{lamp}01000000"));
        room.run(100);
        let name = room.events(1, "07");
        assert_eq!(name[0][3..14], [&[0][..], &hex(lamp), b"lamp"].concat());

        room.ask(1, 0x0405, &format!("{lamp}18cc0100000001"));
        room.run(50);
        let asked = room.events(0, "04");
        assert_eq!(asked, [hex("04040a060201c40a2400000001")]);
        room.ask(0, 0x0409, "060201c40a2401");
        room.run(50);
        assert_eq!(
            room.events(1, "03"),
            [hex(&format!("04030b008000{lamp}0100"))]
        );
        assert_eq!(room.events(0, "03"), [hex("04030b008000060201c40a240100")]);

        // Its name again, with no page: LMP's packets of a request and an answer, 2.5 ms.
        room.ask(1, 0x0419, &format!("{lamp}01000000"));
        room.run(3);
        assert_eq!(room.events(1, "07").len(), 1);

        // Pairing: no key yet, what each can show (one a display and a button, 1), the
        // number both see, both users' yes.
        room.ask(1, 0x0411, "8000");
        room.run(5);
        assert_eq!(room.events(1, "17").len(), 1);
        room.ask(1, 0x040c, lamp);
        room.run(5);
        assert_eq!(room.events(1, "31").len(), 1);
        room.ask(1, 0x042b, &format!("{lamp}010003"));
        room.run(20);
        assert_eq!(room.events(0, "31").len(), 1);
        room.ask(0, 0x042b, "060201c40a24010003");
        room.run(20);
        let numbers = [room.events(0, "33"), room.events(1, "33")];
        assert_eq!(numbers[0][0][9..], numbers[1][0][9..], "both show the same");
        // Six digits: "decimal values of 0x00000000 to 0x000F423F" (Vol 2 Part E 7.7.42).
        let shown = <[u8; 4]>::try_from(&numbers[0][0][9..]).unwrap();
        assert!(u32::from_le_bytes(shown) <= 0xF423F);
        room.ask(0, 0x042c, "060201c40a24");
        room.run(20);
        assert_eq!(room.events(1, "18").len(), 0, "the other has not said yes");
        room.ask(1, 0x042c, lamp);
        room.run(20);
        let all = room.got.clone();
        let key = |who: usize| all[who].iter().find(|p| p[1] == 0x18).unwrap()[9..].to_vec();
        assert_eq!(key(0), key(1));
        // An authenticated key.
        assert_eq!(key(0)[16], 5);
        assert!(all[1].contains(&hex("040603008000")));

        room.got.iter_mut().for_each(Vec::clear);
        room.ask(1, 0x0413, "800001");
        room.run(20);
        assert_eq!(room.events(1, "08"), [hex("04080400800001")]);
        assert_eq!(room.events(0, "08"), [hex("04080400800001")]);

        // Again later, with the key each kept; and with another one.
        let kept: String = key(0)[..16].iter().map(|b| format!("{b:02x}")).collect();
        for (other, status) in [(kept.clone(), 0), ("11".repeat(16), 5)] {
            room.ask(1, 0x0411, "8000");
            room.run(5);
            room.ask(1, 0x040b, &format!("{lamp}{kept}"));
            room.run(20);
            assert_eq!(room.events(0, "17").len(), 1);
            room.ask(0, 0x040b, &format!("060201c40a24{other}"));
            room.run(20);
            assert_eq!(room.events(1, "06"), [vec![4, 6, 3, status, 0x80, 0]]);
        }
    }

    // Whoever asked gives up between the two messages that make a connection: the other end
    // has one, and loses it by its time-out (Vol 6 Part B 4.5.2; 7.7.5's reason 8).
    #[test]
    fn a_connection_given_up_while_it_is_made_ends_at_the_other_end() {
        for reset in [false, true] {
            let mut room = lamp();
            let own = room.all[0].own(0);
            let lamp: String = turned(&own.bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            // A time-out of 100 ms.
            let ask = format!("6000600000 00{lamp}00060006000000 0a0000000000").replace(' ', "");
            room.ask(1, 0x200d, &ask);
            let made = (0..2000).any(|_| {
                // A tenth of a millisecond at a time, as `run` goes.
                room.step();
                !room.all[0].state.links.is_empty()
            });
            assert!(made && room.all[1].state.links.is_empty());
            if reset {
                let now = room.now;
                room.all[1].power_off(now);
            } else {
                room.ask(1, 0x200e, "");
            }
            room.run(200);
            assert!(room.all[0].state.links.is_empty(), "reset: {reset}");
            let ended = room.events(0, "05");
            assert_eq!(ended.len(), 1);
            assert_eq!(ended[0].last(), Some(&8));
        }
    }

    // Vol 2 Part E 7.1.7: the page ends, and the connection's event says "Unknown
    // Connection Identifier". The other never hears of it.
    #[test]
    fn a_call_is_cancelled() {
        let mut room = Room::new(&[Kind::Esp32, Kind::Esp32]);
        let lamp = "020201c40a24";
        for who in 0..2 {
            room.ask(who, 0x0c01, "ffffffffffffff3f");
        }
        room.ask(0, 0x0c1a, "02");
        room.ask(1, 0x0405, &format!("{lamp}18cc0100000001"));
        room.run(5);
        assert_eq!(room.events(1, "03").len(), 0);
        room.ask(1, 0x0408, lamp);
        room.run(50);
        let all = room.got.clone();
        assert!(
            all[1].contains(&hex(&format!("040e0a05080400{lamp}"))),
            "{all:x?}"
        );
        assert_eq!(
            room.events(1, "03"),
            [hex(&format!("04030b020000{lamp}0100"))]
        );
        assert_eq!(room.events(0, "04").len(), 0);
        // None is under way.
        room.ask(1, 0x0408, lamp);
        room.run(5);
        assert_eq!(
            room.events(1, "0e"),
            [hex(&format!("040e0a05080402{lamp}"))]
        );
    }

    // Vol 6 Part B 4.4.2.4.3: "for not more than 1.28 seconds", then the host is told
    // (Vol 2 Part E 7.8.9: "Advertising Timeout", 0x3C).
    #[test]
    fn a_hurried_call_to_one_device_ends() {
        let mut room = Room::new(&[Kind::Esp32]);
        room.ask(0, 0x0c01, "ffffffffffffff3f");
        room.ask(
            0,
            0x2006,
            "a000a000010000060504030201 0700".replace(' ', "").as_str(),
        );
        room.ask(0, 0x200a, "01");
        room.run(1200);
        assert_eq!(room.events(0, "3e01").len(), 0);
        room.run(100);
        let told = room.events(0, "3e01");
        assert_eq!(told.len(), 1);
        assert_eq!(told[0][4], 0x3c);
        assert!(!room.all[0].state.advertising.on);
    }

    #[test]
    fn a_refused_pairing_fails_for_both() {
        let mut room = Room::new(&[Kind::Esp32, Kind::Esp32]);
        let lamp = "020201c40a24";
        for who in 0..2 {
            room.ask(who, 0x0c01, "ffffffffffffff3f");
            room.ask(who, 0x0c56, "01");
        }
        room.ask(0, 0x0c1a, "02");
        room.ask(1, 0x0405, &format!("{lamp}18cc0100000001"));
        room.run(50);
        room.ask(0, 0x0409, "060201c40a2401");
        room.run(50);
        room.ask(1, 0x0411, "8000");
        room.ask(1, 0x040c, lamp);
        room.ask(1, 0x042b, &format!("{lamp}010003"));
        room.run(20);
        room.ask(0, 0x042b, "060201c40a24010003");
        room.run(20);
        room.got.iter_mut().for_each(Vec::clear);
        room.ask(1, 0x042c, lamp);
        room.ask(0, 0x042d, "060201c40a24");
        room.run(20);
        let all = room.got.clone();
        for (who, peer) in [(0, "060201c40a24"), (1, lamp)] {
            assert!(all[who].contains(&hex(&format!("04360705{peer}"))), "{who}");
            assert!(!all[who].iter().any(|p| p[1] == 0x18), "{who}");
        }
        assert!(all[1].contains(&hex("040603058000")));
    }

    #[test]
    fn the_c3_has_no_older_bluetooth() {
        let mut c = started(Kind::Esp32c3, 3);
        for op in [0x0401, 0x0405, 0x0c1a, 0x0c13, 0x0803] {
            c.host(0, &command(op, &[0; 10]));
            let given = heard(&mut c, 5 * MS);
            assert_eq!(given[0][6], error::UNKNOWN_COMMAND, "{op:04x}");
        }
    }
}
