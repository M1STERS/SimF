//! SimF's phone: the other side of a chip's Bluetooth. It finds the devices of the
//! simulation, connects, shows a Bluetooth LE device's services and reads, writes and
//! follows their values, pairs, and opens the serial line of an older Bluetooth device. With
//! it come two devices for chips that look for some: a beacon and a heart-rate sensor.
//!
//! It is a host of its own over SimF's controller (`bluetooth.rs`), which talks to
//! the chips' as another chip would. Nothing leaves the simulation: it uses no radio of
//! this computer.
//!
//! Its ways are a phone's where the Specification leaves them open: it asks for packets of
//! 517 bytes, and pairs when a device asks for it.

mod around;
mod att;
mod host;
mod serial;
mod smp;

use std::collections::VecDeque;

use simf_core::{Air, BluetoothAddress, BluetoothKind, NetworkInput, NetworkOutput};
use simf_mcu::Ticks;

pub use att::{Characteristic, Service, Uuid, properties};

use crate::TICK_HZ;
use crate::bluetooth::name_in;
use around::{Beacon, Sensor};
use att::Ask;
use host::{ATT, Got, Host, LE_SIGNALS, SMP};
use serial::{Came, Line};
use smp::{Do, Key, Smp, Who};

/// The phone's addresses: the older Bluetooth's (less the two the controller adds) and LE's.
const PUBLIC: [u8; 6] = [0x02, 0x53, 0x69, 0x6D, 0x46, 0x10];
const RANDOM: [u8; 6] = [0xC0, 0x53, 0x69, 0x6D, 0x46, 0x12];
/// Its name, for devices that ask.
pub const NAME: &str = "SimF phone";
/// The longest packets of attributes it asks for, as Android's do since version 14.
const MTU: u16 = 517;
/// How long it tries to connect.
const PATIENCE: Ticks = 10 * TICK_HZ;
/// Its LE connections' interval (units of 1.25 ms), latency and time-out (10 ms).
const TIMES: [u16; 3] = [24, 0, 500];
/// The most it keeps of what a serial line said.
const KEPT: usize = 64 * 1024;

/// A device the phone has found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its address.
    pub address: BluetoothAddress,
    /// Its name, if it tells one.
    pub name: Option<String>,
    /// Whether it takes connections.
    pub connectable: bool,
    /// The services it says it has.
    pub services: Vec<Uuid>,
    /// What its maker put in the advertisement: the maker's number, then its data.
    pub maker: Option<(u16, Vec<u8>)>,
    /// How strong it is heard, in dBm.
    pub strength: i8,
}

/// What the phone asks its user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// Type the number the device shows ([`Action::Number`]).
    Type,
    /// The device wants this number typed into it.
    Show(u32),
    /// Does the device show the same number ([`Action::Yes`])?
    Same(u32),
}

/// A connection, as the phone shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connected {
    /// The device.
    pub address: BluetoothAddress,
    /// Its name, if it is known.
    pub name: Option<String>,
    /// Whether what goes over it is encrypted.
    pub encrypted: bool,
    /// Bluetooth LE: its services; empty until they are found.
    pub services: Vec<Service>,
    /// Whether the phone still looks for them.
    pub looking: bool,
    /// The older Bluetooth: the serial line is open.
    pub line: bool,
}

/// What the phone shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// Whether it looks for devices.
    pub looking: bool,
    /// The ones it found.
    pub found: Vec<Found>,
    /// The device it connects to.
    pub connecting: Option<BluetoothAddress>,
    /// The one it is connected to.
    pub connected: Option<Connected>,
    /// What it asks its user.
    pub question: Option<Question>,
    /// The last thing it had to say.
    pub said: Option<String>,
    /// The heart-rate sensor's rate, and whether a chip is connected to it.
    pub heart_rate: u8,
    /// See `heart_rate`.
    pub sensor_connected: bool,
}

/// What its user does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Look for devices, or stop.
    Look(bool),
    /// Connect to a device it found.
    Connect(BluetoothAddress),
    /// End the connection, or the attempt.
    Disconnect,
    /// Read the value with this handle.
    Read(u16),
    /// Write it.
    Write(u16, Vec<u8>),
    /// Turn its news on or off.
    Follow(u16, bool),
    /// Send bytes over the serial line.
    Send(Vec<u8>),
    /// The number asked for, or none.
    Number(Option<u32>),
    /// The numbers are the same, or not.
    Yes(bool),
    /// Forget the keys of earlier pairings.
    Forget,
    /// Set the heart-rate sensor's rate.
    HeartRate(u8),
}

/// The state of a connection that is not shown.
#[derive(Clone)]
struct Link {
    handle: u16,
    peer: BluetoothAddress,
    mtu: u16,
    asked: Option<Ask>,
    waiting: VecDeque<Ask>,
    /// What was refused for want of a pairing, to ask again.
    again: Option<Ask>,
    smp: Smp,
    /// The older Bluetooth's.
    line: Line,
    /// The older Bluetooth: the other's user only sees a question of yes or no, or none.
    can_show: bool,
}

/// The phone, with the devices beside it.
#[derive(Clone)]
pub struct Phone {
    host: Host,
    view: View,
    link: Option<Link>,
    /// The attempt to connect ends then.
    patience: Option<Ticks>,
    keys: Vec<(BluetoothAddress, Key)>,
    /// What the serial line said and nobody took.
    line: Vec<u8>,
    notices: Vec<String>,
    /// Its random numbers.
    seed: u64,
    beacon: Beacon,
    sensor: Sensor,
    /// Whether a chip used its Bluetooth yet: before, nothing is on the air.
    awake: bool,
}

/// Not what it holds: there are keys in it.
impl std::fmt::Debug for Phone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Phone").finish_non_exhaustive()
    }
}

impl Default for Phone {
    fn default() -> Self {
        Phone::new()
    }
}

fn address(kind: u8, bytes: [u8; 6]) -> BluetoothAddress {
    let kind = if kind & 1 == 0 {
        BluetoothKind::Public
    } else {
        BluetoothKind::Random
    };
    BluetoothAddress { kind, bytes }
}

fn classic(bytes: &[u8]) -> BluetoothAddress {
    BluetoothAddress {
        kind: BluetoothKind::Classic,
        bytes: turned(bytes),
    }
}

/// An address as HCI has it, the other way round.
fn turned(bytes: &[u8]) -> [u8; 6] {
    std::array::from_fn(|k| bytes[5 - k])
}

fn word(bytes: &[u8], at: usize) -> u16 {
    match bytes.get(at..at + 2) {
        Some(b) => u16::from_le_bytes([b[0], b[1]]),
        None => 0,
    }
}

/// An address in words, as phones show it.
pub fn address_text(address: BluetoothAddress) -> String {
    crate::bluetooth::words(address).to_uppercase()
}

/// The parts of advertising data: their type and bytes.
fn parts(mut data: &[u8]) -> Vec<(u8, &[u8])> {
    let mut all = Vec::new();
    while let [n, rest @ ..] = data {
        let n = usize::from(*n);
        let Some([kind, bytes @ ..]) = rest.get(..n) else {
            break;
        };
        all.push((*kind, bytes));
        data = &rest[n..];
    }
    all
}

impl Phone {
    /// A phone that waits for its user, and the devices beside it.
    pub fn new() -> Self {
        let mut host = Host::new(PUBLIC, RANDOM);
        let mut name = NAME.as_bytes().to_vec();
        name.resize(248, 0);
        host.command(0, 0x0C13, &name);
        // A smartphone (Assigned Numbers, "Class of Device"); pairing by numbers; the names
        // with an inquiry's answers.
        host.command(0, 0x0C24, &[0x0C, 0x02, 0x5A]);
        host.command(0, 0x0C56, &[1]);
        host.command(0, 0x0C45, &[2]);
        // It tells its name to who asks, and is not to be found.
        host.command(0, 0x0C1A, &[2]);
        let sensor = Sensor::new();
        Phone {
            host,
            view: View {
                heart_rate: sensor.rate,
                ..View::default()
            },
            link: None,
            patience: None,
            keys: Vec::new(),
            line: Vec::new(),
            notices: Vec::new(),
            seed: 0,
            beacon: Beacon::new(),
            sensor,
            awake: false,
        }
    }

    /// What it shows.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// Whether a chip has used Bluetooth.
    pub fn awake(&self) -> bool {
        self.awake
    }

    /// Whether it or the devices beside it deal with someone, so that what goes to and fro
    /// is not to wait.
    pub fn is_busy(&self) -> bool {
        let v = &self.view;
        v.looking || v.connecting.is_some() || v.connected.is_some() || v.sensor_connected
    }

    /// What it had to say since the last call.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// What the serial line said since the last call.
    pub fn take_line(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.line)
    }

    /// A chip did `what` at `at`, in seconds.
    pub fn hear(&mut self, at: f64, what: &NetworkOutput) {
        let NetworkOutput::Air(Air::Bluetooth(air)) = what else {
            return;
        };
        let at = ticks(at);
        self.awake = true;
        for host in [&mut self.host, &mut self.beacon.host, &mut self.sensor.host] {
            host.controller.receive(at, air.clone());
        }
    }

    /// Goes on to `now`, in seconds: what it sends, for every chip.
    pub fn poll(&mut self, now: f64) -> Vec<NetworkInput> {
        if !self.awake {
            return Vec::new();
        }
        let now = ticks(now);
        while let Some(got) = self.host.take(now) {
            match got {
                Got::Event(code, p) => self.event(now, code, &p),
                Got::Data(handle, channel, data) => self.data(now, handle, channel, &data),
            }
        }
        if self.patience.is_some_and(|t| t <= now) {
            self.patience = None;
            // (Its answer, "unknown connection", tells the user.)
            self.host.command(now, 0x200E, &[]);
        }
        self.beacon.poll(now);
        self.sensor.poll(now);
        self.view.sensor_connected = self.sensor.connected();
        [&mut self.host, &mut self.beacon.host, &mut self.sensor.host]
            .into_iter()
            .flat_map(|h| h.controller.take(now))
            .map(|(_, air)| NetworkInput::Air(Air::Bluetooth(air)))
            .collect()
    }

    /// When it next has something to do, in seconds.
    pub fn next(&self) -> Option<f64> {
        if !self.awake {
            return None;
        }
        let hosts = [&self.host, &self.beacon.host, &self.sensor.host];
        let times = |h: &Host| [h.controller.next(), h.controller.next_out()];
        let first = hosts.into_iter().flat_map(times).flatten();
        let own = [self.patience, self.sensor.next()].into_iter().flatten();
        first.chain(own).min().map(|t| t as f64 / TICK_HZ as f64)
    }

    fn say(&mut self, words: String) {
        self.view.said = Some(words.clone());
        self.notices.push(format!("the phone: {words}"));
    }

    fn random(&mut self) -> u64 {
        // SplitMix64.
        self.seed = self.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Its user does `action` at `now`, in seconds. An error in words if it cannot be.
    pub fn act(&mut self, now: f64, action: Action) -> Result<(), String> {
        let now = ticks(now);
        match action {
            Action::Look(on) => self.look(now, on),
            Action::Connect(to) => self.connect(now, to)?,
            Action::Disconnect => self.disconnect(now),
            Action::Read(handle) => self.ask(now, Ask::Read(handle, 0))?,
            Action::Write(handle, bytes) => self.write(now, handle, bytes)?,
            Action::Follow(handle, on) => {
                let news = self.characteristic(handle).and_then(|c| c.news);
                let news = news.ok_or("it does not tell of new values")?;
                self.ask(now, Ask::News(news, handle, on))?;
            }
            Action::Send(bytes) => {
                let line = self.link.as_mut().map(|l| &mut l.line);
                let line = line.filter(|l| l.is_open());
                line.ok_or("the serial line is not open")?.write(&bytes);
                self.send_line(now);
            }
            Action::Number(number) => {
                self.view.question = None;
                if let Some(link) = &mut self.link {
                    let todo = link.smp.typed(number);
                    self.pairing(now, todo);
                }
            }
            Action::Yes(yes) => {
                self.view.question = None;
                self.confirm(now, yes);
            }
            Action::Forget => self.keys.clear(),
            Action::HeartRate(rate) => {
                self.sensor.rate = rate;
                self.view.heart_rate = rate;
            }
        }
        Ok(())
    }

    fn look(&mut self, now: Ticks, on: bool) {
        if on == self.view.looking {
            return;
        }
        self.view.looking = on;
        if on {
            self.view.found.clear();
            // Active, all the time, every report.
            self.host.command(now, 0x200B, &[1, 0x60, 0, 0x60, 0, 1, 0]);
            self.inquire(now);
        } else {
            self.host.command(now, 0x0402, &[]);
        }
        self.host.command(now, 0x200C, &[on.into(), 0]);
    }

    /// Asks which devices of the older Bluetooth are near: for 4 x 1.28 s.
    fn inquire(&mut self, now: Ticks) {
        self.host.command(now, 0x0401, &[0x33, 0x8B, 0x9E, 4, 0]);
    }

    fn connect(&mut self, now: Ticks, to: BluetoothAddress) -> Result<(), String> {
        if self.view.connected.is_some() || self.view.connecting.is_some() {
            return Err("the phone has a connection already: end it first".into());
        }
        self.look(now, false);
        self.view.connecting = Some(to);
        self.view.said = None;
        let mut address = to.bytes;
        address.reverse();
        if to.kind == BluetoothKind::Classic {
            let mut p = address.to_vec();
            p.extend([0x18, 0xCC, 1, 0, 0, 0, 1]);
            self.host.command(now, 0x0405, &p);
        } else {
            let mut p = vec![
                0x60,
                0,
                0x60,
                0,
                0,
                (to.kind == BluetoothKind::Random).into(),
            ];
            p.extend(address);
            p.push(1);
            for n in [TIMES[0], TIMES[0], TIMES[1], TIMES[2], 0, 0] {
                p.extend(n.to_le_bytes());
            }
            self.host.command(now, 0x200D, &p);
            self.patience = Some(now + PATIENCE);
        }
        Ok(())
    }

    fn disconnect(&mut self, now: Ticks) {
        if let Some(link) = &mut self.link {
            link.line.close();
            let [low, high] = link.handle.to_le_bytes();
            self.send_line(now);
            self.host.command(now, 0x0406, &[low, high, 0x13]);
        } else if self.patience.is_some() {
            self.patience = Some(now);
        } else if let Some(to) = self.view.connecting {
            let mut address = to.bytes;
            address.reverse();
            self.host.command(now, 0x0408, &address);
        }
    }

    fn characteristic(&mut self, handle: u16) -> Option<&mut Characteristic> {
        let connected = self.view.connected.as_mut()?;
        connected
            .services
            .iter_mut()
            .flat_map(|s| &mut s.characteristics)
            .find(|c| c.handle == handle)
    }

    fn write(&mut self, now: Ticks, handle: u16, bytes: Vec<u8>) -> Result<(), String> {
        let c = self
            .characteristic(handle)
            .ok_or("the device has no such value")?;
        let quiet = c.properties & properties::WRITE == 0;
        c.refused = None;
        let link = self.link.as_ref().ok_or("the phone is not connected")?;
        let most = usize::from(link.mtu) - 3;
        if quiet {
            if bytes.len() > most {
                return Err(format!("the device takes {most} bytes at once here"));
            }
            let mut p = vec![0x52];
            p.extend(handle.to_le_bytes());
            p.extend(&bytes);
            let to = link.handle;
            self.host.send(now, to, ATT, &p);
            self.wrote(handle, bytes);
            Ok(())
        } else if bytes.len() > most {
            if bytes.len() > 512 {
                return Err("a value has 512 bytes at the most".into());
            }
            self.ask(now, Ask::Prepare(handle, bytes, 0))
        } else {
            self.ask(now, Ask::Write(handle, bytes))
        }
    }

    /// The value the user sees is the one written.
    fn wrote(&mut self, handle: u16, bytes: Vec<u8>) {
        if let Some(c) = self.characteristic(handle) {
            c.value = Some(bytes);
        }
    }

    // Attributes.

    /// Asks the device something, after what was asked before.
    fn ask(&mut self, now: Ticks, ask: Ask) -> Result<(), String> {
        let link = self.link.as_mut().ok_or("the phone is not connected")?;
        link.waiting.push_back(ask);
        self.ask_next(now);
        Ok(())
    }

    fn ask_next(&mut self, now: Ticks) {
        let Some(link) = &mut self.link else { return };
        if link.asked.is_some() || link.again.is_some() {
            return;
        }
        let Some(ask) = link.waiting.pop_front() else {
            return;
        };
        link.asked = Some(ask.clone());
        let (handle, mtu) = (link.handle, link.mtu);
        let all = self.view.connected.as_ref().map(|c| &c.services);
        let properties = |value: u16| {
            let mut every = all.into_iter().flatten().flat_map(|s| &s.characteristics);
            every
                .find(|c| c.handle == value)
                .map_or(0, |c| c.properties)
        };
        let mut packet = ask.packet(properties, mtu);
        if let Ask::Characteristics(k, _) = ask
            && let Some(service) = all.and_then(|a| a.get(k))
        {
            packet[3..5].copy_from_slice(&service.end.to_le_bytes());
        }
        self.host.send(now, handle, ATT, &packet);
    }

    /// The first question not of the search is over: what is left to look for.
    fn looked(&mut self, now: Ticks) {
        let over = self
            .link
            .as_ref()
            .is_none_or(|l| l.asked.is_none() && l.waiting.is_empty() && l.again.is_none());
        if let (true, Some(c)) = (over, &mut self.view.connected) {
            c.looking = false;
        }
        self.ask_next(now);
    }

    fn queue_first(&mut self, asks: Vec<Ask>) {
        if let Some(link) = &mut self.link {
            for ask in asks.into_iter().rev() {
                link.waiting.push_front(ask);
            }
        }
    }

    fn attributes(&mut self, now: Ticks, p: &[u8]) {
        let Some(code) = p.first() else { return };
        let Some(link) = &mut self.link else { return };
        let handle = link.handle;
        match code {
            // News, and news that waits for an answer.
            0x1B | 0x1D => {
                let value = word(p, 1);
                if let Some(c) = self.characteristic(value) {
                    c.value = Some(p.get(3..).unwrap_or(&[]).to_vec());
                    c.told += 1;
                }
                if *code == 0x1D {
                    self.host.send(now, handle, ATT, &[0x1E]);
                }
                return;
            }
            // It asks the phone: how long its packets may be, or for attributes, of which
            // the phone has none.
            0x02 => {
                link.mtu = word(p, 1).clamp(23, MTU);
                let [low, high] = MTU.to_le_bytes();
                return self.host.send(now, handle, ATT, &[3, low, high]);
            }
            0x04 | 0x06 | 0x08 | 0x10 => {
                let from = [
                    p[0],
                    word(p, 1).to_le_bytes()[0],
                    word(p, 1).to_le_bytes()[1],
                ];
                let answer = [1, from[0], from[1], from[2], 0x0A];
                return self.host.send(now, handle, ATT, &answer);
            }
            0x0A | 0x0C | 0x12 | 0x16 | 0x18 => {
                return self.host.send(now, handle, ATT, &[1, *code, 0, 0, 0x06]);
            }
            _ => {}
        }
        let Some(ask) = link.asked.take() else { return };
        if *code == 1 {
            self.refused(now, ask, p.get(4).copied().unwrap_or(0));
        } else {
            self.answered(ask, p);
        }
        self.looked(now);
    }

    fn refused(&mut self, now: Ticks, ask: Ask, error: u8) {
        // It wants a pairing or encryption first: the phone sees to it and asks again.
        if matches!(error, 0x05 | 0x0F) {
            let open = !self.encrypted();
            let link = self.link.as_mut().filter(|l| l.again.is_none());
            if let (Some(link), true) = (link, open) {
                link.again = Some(ask);
                return self.secure(now);
            }
        }
        // The end of a search is an error too: "Attribute Not Found".
        match ask {
            Ask::Services(_) => self.found_services(),
            Ask::Characteristics(k, _) => self.found_all(k),
            _ => {
                if let Some(c) = ask.value().and_then(|h| self.characteristic(h)) {
                    c.refused = Some(att::why(error));
                }
            }
        }
    }

    fn encrypted(&self) -> bool {
        self.view.connected.as_ref().is_some_and(|c| c.encrypted)
    }

    /// All services are known: their characteristics are next.
    fn found_services(&mut self) {
        let Some(c) = &self.view.connected else {
            return;
        };
        let asks: Vec<_> = (0..c.services.len())
            .map(|k| Ask::Characteristics(k, c.services[k].start))
            .collect();
        self.queue_first(asks);
    }

    fn answered(&mut self, ask: Ask, p: &[u8]) {
        match ask {
            Ask::Mtu(_) => {
                if let Some(link) = &mut self.link {
                    link.mtu = word(p, 1).clamp(23, MTU);
                }
            }
            Ask::Services(from) => {
                let n = usize::from(p.get(1).copied().unwrap_or(0));
                let mut end = 0xffff;
                if let (Some(c), true) = (&mut self.view.connected, n > 4) {
                    for one in p[2..].chunks_exact(n) {
                        end = word(one, 2);
                        c.services.extend(Uuid::read(&one[4..]).map(|uuid| Service {
                            uuid,
                            start: word(one, 0),
                            end,
                            characteristics: Vec::new(),
                        }));
                    }
                }
                // (An end that does not go on would be asked for again and again.)
                if end == 0xffff || end < from {
                    self.found_services();
                } else {
                    self.queue_first(vec![Ask::Services(end + 1)]);
                }
            }
            Ask::Characteristics(k, from) => self.found_characteristics(k, from, p),
            Ask::Descriptors(from, to) => self.found_descriptors(from, to, p),
            Ask::Describe(_, of) => {
                let text = String::from_utf8_lossy(&p[1..]).into_owned();
                if let Some(c) = self.characteristic(of) {
                    c.description = Some(text);
                }
            }
            Ask::Read(handle, from) => {
                let mtu = self.link.as_ref().map_or(23, |l| l.mtu);
                let part = &p[1..];
                if let Some(c) = self.characteristic(handle) {
                    c.refused = None;
                    let value = c.value.get_or_insert_default();
                    value.truncate(from.into());
                    value.extend(part);
                }
                // A full packet: there may be more (Vol 3 Part G 4.8.3), up to the longest
                // value, 512 bytes (Part F 3.2.9).
                let next = from + part.len() as u16;
                if part.len() == usize::from(mtu) - 1 && next < 512 {
                    self.queue_first(vec![Ask::Read(handle, next)]);
                }
            }
            Ask::Write(handle, bytes) => self.wrote(handle, bytes),
            Ask::Prepare(handle, bytes, from) => {
                let next = from + p.len().saturating_sub(5);
                if next < bytes.len() && next > from {
                    self.queue_first(vec![Ask::Prepare(handle, bytes, next)]);
                } else {
                    self.wrote(handle, bytes);
                    self.queue_first(vec![Ask::Execute(handle)]);
                }
            }
            Ask::Execute(_) => {}
            Ask::News(_, value, on) => {
                if let Some(c) = self.characteristic(value) {
                    c.subscribed = on;
                    c.refused = None;
                }
            }
        }
    }

    fn found_characteristics(&mut self, k: usize, from: u16, p: &[u8]) {
        let n = usize::from(p.get(1).copied().unwrap_or(0));
        let service = self.view.connected.as_mut();
        let Some(service) = service.and_then(|c| c.services.get_mut(k)) else {
            return;
        };
        let mut last = service.end;
        if n > 5 {
            for one in p[2..].chunks_exact(n) {
                last = word(one, 0);
                if let Some(before) = service.characteristics.last_mut() {
                    before.end = last.saturating_sub(1);
                }
                service
                    .characteristics
                    .extend(Uuid::read(&one[5..]).map(|uuid| Characteristic {
                        uuid,
                        handle: word(one, 3),
                        end: service.end,
                        properties: one[2],
                        news: None,
                        description: None,
                        value: None,
                        subscribed: false,
                        told: 0,
                        refused: None,
                    }));
            }
        }
        if last < service.end && last >= from {
            self.queue_first(vec![Ask::Characteristics(k, last + 1)]);
        } else {
            self.found_all(k);
        }
    }

    /// All characteristics of service `k` are known: their descriptors are next.
    fn found_all(&mut self, k: usize) {
        let service = self.view.connected.as_ref().and_then(|c| c.services.get(k));
        let all = service.into_iter().flat_map(|s| &s.characteristics);
        let asks = all
            .filter(|c| c.end > c.handle)
            .map(|c| Ask::Descriptors(c.handle + 1, c.end))
            .collect();
        self.queue_first(asks);
    }

    fn found_descriptors(&mut self, from: u16, to: u16, p: &[u8]) {
        let n = if p.get(1) == Some(&1) { 4 } else { 18 };
        let mut last = to;
        let mut asks = Vec::new();
        for one in p.get(2..).unwrap_or(&[]).chunks_exact(n) {
            last = word(one, 0);
            let kind = Uuid::read(&one[2..]).and_then(|u| u.number());
            let all = self.view.connected.iter_mut().flat_map(|c| &mut c.services);
            let of = all
                .flat_map(|s| &mut s.characteristics)
                .find(|c| c.handle < from && to <= c.end);
            match (kind, of) {
                (Some(0x2902), Some(c)) => c.news = Some(last),
                (Some(0x2901), Some(c)) => asks.push(Ask::Describe(last, c.handle)),
                _ => {}
            }
        }
        if last < to && last >= from {
            asks.push(Ask::Descriptors(last + 1, to));
        }
        self.queue_first(asks);
    }

    // Security.

    /// Encrypts the connection, with the key of an earlier pairing or a new one.
    fn secure(&mut self, now: Ticks) {
        let Some(peer) = self.link.as_ref().map(|l| l.peer) else {
            return;
        };
        if let Some(key) = self.key(peer) {
            return self.pairing(now, vec![Do::Encrypt(key)]);
        }
        let mut random = [0; 16];
        random[..8].copy_from_slice(&self.random().to_le_bytes());
        random[8..].copy_from_slice(&self.random().to_le_bytes());
        let who = |a: BluetoothAddress| {
            let mut address = a.bytes;
            address.reverse();
            Who {
                random: a.kind == BluetoothKind::Random,
                address,
            }
        };
        let own = BluetoothAddress {
            kind: BluetoothKind::Random,
            bytes: RANDOM,
        };
        if let Some(link) = self.link.as_mut().filter(|l| !l.smp.busy()) {
            let todo = link.smp.start(who(own), who(peer), random);
            self.pairing(now, todo);
        }
    }

    fn key(&self, peer: BluetoothAddress) -> Option<Key> {
        let mut keys = self.keys.iter();
        keys.find(|(of, _)| *of == peer).map(|(_, key)| *key)
    }

    fn keep(&mut self, peer: BluetoothAddress, key: Option<Key>) {
        self.keys.retain(|(of, _)| *of != peer);
        self.keys.extend(key.map(|key| (peer, key)));
    }

    fn pairing(&mut self, now: Ticks, todo: Vec<Do>) {
        for one in todo {
            let Some((handle, peer)) = self.link.as_ref().map(|l| (l.handle, l.peer)) else {
                return;
            };
            match one {
                Do::Send(p) => self.host.send(now, handle, SMP, &p),
                Do::Show(number) => self.view.question = Some(Question::Show(number)),
                Do::Ask => self.view.question = Some(Question::Type),
                Do::Encrypt(key) => {
                    let mut p = handle.to_le_bytes().to_vec();
                    p.extend(key.random);
                    p.extend(key.diversifier.to_le_bytes());
                    p.extend(key.key);
                    self.host.command(now, 0x2019, &p);
                }
                Do::Keep(key) => self.keep(peer, Some(key)),
                Do::Over => self.ask_again(now),
                // It asked for security, and there is no key yet.
                Do::Failed(0) => self.secure(now),
                Do::Failed(reason) => {
                    self.view.question = None;
                    self.say(format!("pairing failed: {}", smp::why(reason)));
                    self.not_secured(now, "the phone is not paired with it");
                }
            }
        }
    }

    /// What was to be asked again is refused.
    fn not_secured(&mut self, now: Ticks, why: &str) {
        let again = self.link.as_mut().and_then(|l| l.again.take());
        if let Some(c) = again
            .and_then(|a| a.value())
            .and_then(|h| self.characteristic(h))
        {
            c.refused = Some(why.into());
        }
        self.looked(now);
    }

    /// The user compared the numbers of the older Bluetooth's pairing.
    fn confirm(&mut self, now: Ticks, yes: bool) {
        let peer = self.link.as_ref().map(|l| l.peer);
        if let Some(mut address) = peer.map(|p| p.bytes) {
            address.reverse();
            let op = if yes { 0x042C } else { 0x042D };
            self.host.command(now, op, &address);
        }
    }

    // The older Bluetooth's serial line.

    fn send_line(&mut self, now: Ticks) {
        let Some(link) = &mut self.link else { return };
        let handle = link.handle;
        for p in link.line.take() {
            self.host.send_whole(now, handle, &p, 1021);
        }
    }

    fn data(&mut self, now: Ticks, handle: u16, channel: u16, data: &[u8]) {
        let Some(link) = self.link.as_mut().filter(|l| l.handle == handle) else {
            return;
        };
        if link.peer.kind == BluetoothKind::Classic {
            for came in link.line.heard(channel, data) {
                match came {
                    Came::Open => {
                        if let Some(c) = &mut self.view.connected {
                            c.line = true;
                        }
                    }
                    Came::Bytes(bytes) => {
                        self.line.extend(bytes);
                        let over = self.line.len().saturating_sub(KEPT);
                        self.line.drain(..over);
                    }
                    Came::Failed(why) => {
                        self.say(why.into());
                        self.disconnect(now);
                    }
                    Came::Closed => {
                        if let Some(c) = &mut self.view.connected {
                            c.line = false;
                        }
                        self.say("the device closed the serial line".into());
                        self.disconnect(now);
                    }
                }
            }
            return self.send_line(now);
        }
        match (channel, data) {
            (ATT, _) => self.attributes(now, data),
            (SMP, _) => {
                let number = (self.random() % 1_000_000) as u32;
                let key = self.key(self.link.as_ref().map_or(address(0, [0; 6]), |l| l.peer));
                let todo = match &mut self.link {
                    Some(link) => link.smp.heard(data, number, key),
                    None => Vec::new(),
                };
                self.pairing(now, todo);
            }
            // "Connection Parameter Update Request" (Vol 3 Part A 4.20): the phone takes
            // the times, if they are ones it can.
            (LE_SIGNALS, [0x12, id, _, _, times @ ..]) if times.len() >= 8 => {
                let t: Vec<u16> = (0..4).map(|k| word(times, 2 * k)).collect();
                let good = (6..=3200).contains(&t[0]) && t[0] <= t[1] && t[2] < 500;
                let answer = [0x13, *id, 2, 0, (!good).into(), 0];
                self.host.send(now, handle, LE_SIGNALS, &answer);
                if good {
                    let mut p = handle.to_le_bytes().to_vec();
                    p.extend(&times[..8]);
                    p.extend([0; 4]);
                    self.host.command(now, 0x2013, &p);
                }
            }
            _ => {}
        }
    }

    // Events.

    fn event(&mut self, now: Ticks, code: u8, p: &[u8]) {
        match (code, p) {
            // Advertisements.
            (0x3E, [2, 1, kind, own, rest @ ..]) if rest.len() > 7 => {
                let who = address(*own, turned(rest));
                let data = &rest[7..rest.len() - 1];
                self.heard_of(who, Some(*kind), data, rest[rest.len() - 1] as i8);
            }
            // Devices of the older Bluetooth: an inquiry's answers with their data.
            (0x2F, [1, rest @ ..]) if rest.len() > 14 => {
                let who = classic(rest);
                let strength = rest[13] as i8;
                self.heard_of(who, None, &rest[14..], strength);
                if self.found(who).is_some_and(|f| f.name.is_none()) {
                    let mut ask = rest[..6].to_vec();
                    ask.extend([1, 0, 0, 0]);
                    self.host.command(now, 0x0419, &ask);
                }
            }
            (0x07, [0, rest @ ..]) if rest.len() > 6 => {
                let name: Vec<u8> = rest[6..].iter().copied().take_while(|b| *b != 0).collect();
                let name = String::from_utf8_lossy(&name).into_owned();
                let who = classic(rest);
                if let Some(f) = self.found(who) {
                    f.name = (!name.is_empty()).then_some(name);
                }
            }
            (0x01, _) if self.view.looking => self.inquire(now),
            // Someone wants to connect to it: "Rejected due to Unacceptable BD_ADDR".
            (0x04, _) if p.len() >= 6 => {
                let mut answer = p[..6].to_vec();
                answer.push(0x0F);
                self.host.command(now, 0x040A, &answer);
            }
            // Connected, or not.
            (0x3E, [1, status, low, high, _, own, rest @ ..]) if rest.len() > 5 => {
                self.patience = None;
                let who = address(*own, turned(rest));
                let handle = u16::from_le_bytes([*low, *high]);
                self.connected(now, *status, handle, who);
            }
            (0x03, [status, low, high, rest @ ..]) if rest.len() > 5 => {
                let handle = u16::from_le_bytes([*low, *high]);
                self.connected(now, *status, handle, classic(rest));
            }
            (0x05, [_, _, _, reason]) => {
                let was = self.link.take();
                self.view.question = None;
                self.view.connected = None;
                if was.is_some() {
                    self.say(match reason {
                        0x16 => "disconnected".into(),
                        0x13 => "the device ended the connection".into(),
                        0x08 => "the device does not answer any more".into(),
                        0x3D => {
                            "the device has another key: forget the pairings, here or there".into()
                        }
                        _ => format!("the connection was lost (reason 0x{reason:02x})"),
                    });
                }
            }
            // Encryption: LE's, and the older one's, after which the serial line starts.
            (0x08, [status, _, _, on]) => self.now_encrypted(now, *status, *on != 0),
            (0x30, [status, ..]) => self.now_encrypted(now, *status, true),
            // The older Bluetooth's pairing: its key, what the phone can show (a display and
            // yes or no), the number.
            (0x17, _) if p.len() >= 6 => {
                match self.key(classic(p)) {
                    Some(key) => {
                        let mut answer = p[..6].to_vec();
                        answer.extend(key.key);
                        self.host.command(now, 0x040B, &answer);
                    }
                    None => self.host.command(now, 0x040C, &p[..6]),
                };
            }
            (0x31, _) if p.len() >= 6 => {
                let mut answer = p[..6].to_vec();
                answer.extend([1, 0, 3]);
                self.host.command(now, 0x042B, &answer);
            }
            (0x32, _) if p.len() >= 9 => {
                if let Some(link) = &mut self.link {
                    // DisplayYesNo is the only one that can compare.
                    link.can_show = p[6] == 1;
                }
            }
            (0x33, _) if p.len() >= 10 => {
                let number = u32::from_le_bytes([p[6], p[7], p[8], p[9]]);
                if self.link.as_ref().is_some_and(|l| l.can_show) {
                    self.view.question = Some(Question::Same(number));
                } else {
                    self.confirm(now, true);
                }
            }
            (0x18, _) if p.len() >= 22 => {
                let key = Key {
                    key: std::array::from_fn(|k| p[6 + k]),
                    ..Key::default()
                };
                self.keep(classic(p), Some(key));
            }
            (0x36, _) => self.view.question = None,
            (0x06, [status, low, high]) => {
                let peer = self.link.as_ref().map(|l| l.peer);
                match (status, peer) {
                    (0, _) => self.host.command(now, 0x0413, &[*low, *high, 1]),
                    // The device has another key, or none any more: anew.
                    (_, Some(peer)) if self.key(peer).is_some() => {
                        self.keep(peer, None);
                        self.host.command(now, 0x0411, &[*low, *high]);
                    }
                    _ => {
                        self.say("pairing failed: it was refused".into());
                        self.disconnect(now);
                    }
                }
            }
            _ => {}
        }
    }

    fn now_encrypted(&mut self, now: Ticks, status: u8, on: bool) {
        let Some(link) = &mut self.link else { return };
        let peer = link.peer;
        if status != 0 {
            if peer.kind != BluetoothKind::Classic && self.key(peer).is_some() {
                // The device lost its key: a new pairing.
                self.keep(peer, None);
                return self.secure(now);
            }
            self.say("the connection could not be encrypted".into());
            return self.not_secured(now, "it wants the connection encrypted");
        }
        if let Some(c) = &mut self.view.connected {
            c.encrypted = on;
        }
        self.view.question = None;
        if peer.kind == BluetoothKind::Classic {
            link.line.start();
            self.send_line(now);
        } else if !link.smp.keys_to_come() {
            self.ask_again(now);
        }
    }

    /// Asks once more what was refused for want of a pairing.
    fn ask_again(&mut self, now: Ticks) {
        let Some(link) = &mut self.link else { return };
        if let Some(ask) = link.again.take() {
            link.waiting.push_front(ask);
            self.ask_next(now);
        }
    }

    fn found(&mut self, who: BluetoothAddress) -> Option<&mut Found> {
        self.view.found.iter_mut().find(|f| f.address == who)
    }

    /// A device was heard. `kind`: LE's kind of advertisement.
    fn heard_of(&mut self, who: BluetoothAddress, kind: Option<u8>, data: &[u8], strength: i8) {
        if !self.view.looking {
            return;
        }
        if self.found(who).is_none() {
            self.view.found.push(Found {
                address: who,
                name: None,
                connectable: false,
                services: Vec::new(),
                maker: None,
                strength,
            });
        }
        let Some(found) = self.found(who) else { return };
        found.strength = strength;
        // (An answer to a scan says nothing of it.)
        if kind != Some(4) {
            found.connectable = matches!(kind, None | Some(0 | 1));
        }
        if let Some(name) = name_in(data) {
            found.name = Some(name);
        }
        for (kind, bytes) in parts(data) {
            let size = match kind {
                2 | 3 => 2,
                6 | 7 => 16,
                0xff if bytes.len() >= 2 => {
                    found.maker = Some((word(bytes, 0), bytes[2..].to_vec()));
                    continue;
                }
                _ => continue,
            };
            for uuid in bytes.chunks_exact(size).filter_map(Uuid::read) {
                if !found.services.contains(&uuid) {
                    found.services.push(uuid);
                }
            }
        }
    }

    fn connected(&mut self, now: Ticks, status: u8, handle: u16, who: BluetoothAddress) {
        let wanted = self.view.connecting.take();
        if status != 0 {
            if wanted.is_some() {
                self.say(match status {
                    0x0D..=0x0F => "the device refused the connection".into(),
                    _ => "the device did not answer".into(),
                });
            }
            return;
        }
        let name = self.found(who).and_then(|f| f.name.clone());
        let le = who.kind != BluetoothKind::Classic;
        self.view.connected = Some(Connected {
            address: who,
            name,
            encrypted: false,
            services: Vec::new(),
            looking: le,
            line: false,
        });
        self.link = Some(Link {
            handle,
            peer: who,
            mtu: 23,
            asked: None,
            waiting: VecDeque::from(if le {
                vec![Ask::Mtu(MTU), Ask::Services(1)]
            } else {
                Vec::new()
            }),
            again: None,
            smp: Smp::default(),
            line: Line::default(),
            can_show: false,
        });
        self.line.clear();
        if le {
            self.ask_next(now);
        } else {
            self.host.command(now, 0x0411, &handle.to_le_bytes());
        }
    }
}

/// Seconds in ticks.
fn ticks(seconds: f64) -> Ticks {
    (seconds * TICK_HZ as f64).round() as Ticks
}
