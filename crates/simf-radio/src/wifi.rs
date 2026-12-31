//! The Wi-Fi radio's state, as the driver's functions and the network outside see it. It
//! knows nothing of the chip nor of the program's memory: [`crate::driver`] reads the calls' arguments
//! and hands the program what waits here.
//!
//! What it does follows ESP-IDF v5.5.1's Wi-Fi guide (docs/en/api-guides/wifi.rst, "the
//! guide" below) and the header of the driver. The guide gives no times: those below are
//! SimF's assumptions.
//!
//! Its state at a time depends only on the calls and the inputs up to it, whenever
//! [`Radio::settle`] is called, so that a run in other pieces gives the same.

use std::collections::VecDeque;

use simf_core::{Air, NetworkInput, NetworkOutput, Side};
use simf_mcu::Ticks;

use crate::TICK_HZ;

const US: Ticks = TICK_HZ / 1_000_000;
/// A frame's time on the air, whatever its length (assumed).
const FRAME: Ticks = 200 * US;
/// From a call to connect to its result (assumed).
const CONNECT: Ticks = 50_000 * US;
/// A scan (assumed).
const SCAN: Ticks = 100_000 * US;
/// From a call to its event, where the driver answers at once (assumed).
const SOON: Ticks = 100 * US;
/// How long an ESP-NOW packet's sender waits for the other radio to say that it arrived,
/// with its repetitions (assumed).
const ANSWER: Ticks = 50_000 * US;
/// Frames waiting to leave, and frames received that the driver has not handed over: at
/// most this many, the driver's default number of dynamic buffers each way (the header's
/// CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM and ..._RX_BUFFER_NUM).
const BUFFERS: usize = 32;
/// The longest frame: 1500 bytes after the two addresses and the type.
const LONGEST: usize = 1514;
/// The signal strength it tells of, in dBm (made up: SimF has no distances).
pub(crate) const RSSI: i8 = -50;
/// The address of the access point a station finds: made up, locally administered.
pub(crate) const BSSID: [u8; 6] = [0x02, 0x53, 0x69, 0x6D, 0x46, 0x01];
/// The name the access point a station finds has, when neither the user nor the program
/// names one.
const ANY_NAME: &[u8] = b"SimF";

/// esp_err_t's values.
pub(crate) mod err {
    pub(crate) const OK: u32 = 0;
    pub(crate) const FAIL: u32 = 0xFFFF_FFFF;
    pub(crate) const NO_MEM: u32 = 0x101;
    pub(crate) const INVALID_ARG: u32 = 0x102;
    pub(crate) const NOT_FOUND: u32 = 0x105;
    pub(crate) const NOT_INIT: u32 = 0x3001;
    pub(crate) const NOT_STARTED: u32 = 0x3002;
    pub(crate) const NOT_STOPPED: u32 = 0x3003;
    pub(crate) const IF: u32 = 0x3004;
    pub(crate) const MODE: u32 = 0x3005;
    pub(crate) const STATE: u32 = 0x3006;
    pub(crate) const CONN: u32 = 0x3007;
    pub(crate) const SSID: u32 = 0x300A;
    pub(crate) const PASSWORD: u32 = 0x300B;
    pub(crate) const NOT_CONNECT: u32 = 0x300F;
    pub(crate) const NOT_ASSOC: u32 = 0x3015;
    /// ESP-NOW's (esp_now.h).
    pub(crate) mod now {
        pub(crate) const NOT_INIT: u32 = 0x3065;
        pub(crate) const ARG: u32 = 0x3066;
        pub(crate) const NO_MEM: u32 = 0x3067;
        pub(crate) const FULL: u32 = 0x3068;
        pub(crate) const NOT_FOUND: u32 = 0x3069;
        pub(crate) const EXIST: u32 = 0x306B;
        pub(crate) const IF: u32 = 0x306C;
        pub(crate) const CHAN: u32 = 0x306D;
    }
}

/// wifi_auth_mode_t's values SimF uses.
pub(crate) const AUTH_OPEN: u32 = 0;
const AUTH_WEP: u32 = 1;
const AUTH_WPA2_PSK: u32 = 3;
/// The strongest mode a personal access point takes, WPA2/WPA3 mixed.
const AUTH_WPA2_WPA3_PSK: u32 = 7;

/// wifi_err_reason_t's values SimF gives (the guide's "Wi-Fi Reason Code").
const REASON_ASSOC_LEAVE: u8 = 8;
const REASON_ASSOC_TOOMANY: u8 = 5;
const REASON_BEACON_TIMEOUT: u8 = 200;
const REASON_NO_AP_FOUND: u8 = 201;
const REASON_HANDSHAKE_TIMEOUT: u8 = 204;
const REASON_INCOMPATIBLE_SECURITY: u8 = 210;
const REASON_AUTHMODE_THRESHOLD: u8 = 211;

/// The bits of wifi_mode_t: a station, an access point.
const STATION: u32 = 1;
const ACCESS_POINT: u32 = 2;

pub(crate) type Call = Result<(), u32>;

/// An interface's settings, those SimF uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StationConfig {
    pub(crate) ssid: Vec<u8>,
    pub(crate) password: Vec<u8>,
    /// The weakest security it accepts.
    pub(crate) threshold: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ApConfig {
    pub(crate) ssid: Vec<u8>,
    pub(crate) password: Vec<u8>,
    pub(crate) authmode: u32,
    pub(crate) channel: u8,
    pub(crate) max_connection: u8,
}

/// The network a station finds: `None` for one that has any name and takes any password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Network {
    pub(crate) name: String,
    pub(crate) password: Option<String>,
}

/// An access point as a scan or a connection tells of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) ssid: Vec<u8>,
    pub(crate) authmode: u32,
    pub(crate) bssid: [u8; 6],
    pub(crate) channel: u8,
}

/// An ESP-NOW peer (esp_now_peer_info_t).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Peer {
    pub(crate) mac: [u8; 6],
    pub(crate) key: [u8; 16],
    /// 0: the one the radio is on.
    pub(crate) channel: u8,
    pub(crate) side: Side,
    pub(crate) encrypt: bool,
    /// The program's own pointer.
    pub(crate) private: u32,
}

/// Not its key.
impl std::fmt::Debug for Peer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Peer")
            .field("mac", &self.mac)
            .finish_non_exhaustive()
    }
}

/// The most peers, and the most of them with encryption (ESP_NOW_MAX_TOTAL_PEER_NUM and
/// ESP_NOW_MAX_ENCRYPT_PEER_NUM).
pub(crate) const PEERS: usize = 20;
pub(crate) const SECRET_PEERS: usize = 6;
/// The longest packet of ESP-NOW 2.0 (ESP_NOW_MAX_DATA_LEN_V2), the version ESP-IDF v5.5
/// has.
pub(crate) const NOW_LONGEST: usize = 1470;
/// The address that means every radio.
pub(crate) const ALL: [u8; 6] = [0xff; 6];

/// ESP-NOW, once `esp_now_init` was called.
#[derive(Debug, Clone, Default)]
struct Now {
    peers: Vec<Peer>,
    /// The primary master key (esp_now_set_pmk).
    primary: [u8; 16],
    /// Packets sent whose arrival is not known yet.
    waiting: Vec<Packet>,
}

/// An ESP-NOW packet between two addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Packet {
    pub(crate) from: [u8; 6],
    pub(crate) to: [u8; 6],
    pub(crate) bytes: Vec<u8>,
}

/// The driver's events (wifi_event_t) SimF posts, with what each says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    ScanDone {
        found: u8,
    },
    StationStart,
    StationStop,
    StationConnected(Found),
    StationDisconnected {
        ssid: Vec<u8>,
        reason: u8,
        bssid: [u8; 6],
    },
    ApStart,
    ApStop,
    ApJoined {
        mac: [u8; 6],
        aid: u8,
    },
    ApLeft {
        mac: [u8; 6],
        aid: u8,
        reason: u8,
    },
    ApWrongPassword {
        mac: [u8; 6],
    },
}

impl Event {
    /// The interface it is about.
    fn side(&self) -> Side {
        match self {
            Event::ScanDone { .. }
            | Event::StationStart
            | Event::StationStop
            | Event::StationConnected(_)
            | Event::StationDisconnected { .. } => Side::Station,
            Event::ApStart
            | Event::ApStop
            | Event::ApJoined { .. }
            | Event::ApLeft { .. }
            | Event::ApWrongPassword { .. } => Side::AccessPoint,
        }
    }
}

/// What waits for the driver's interrupt to hand it to the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ready {
    Event(Event),
    Frame(Side, Vec<u8>),
    /// A frame given to `esp_wifi_internal_tx` left, or was dropped.
    Sent(Side, bool),
    /// An ESP-NOW packet arrived.
    Packet(Packet),
    /// One the program sent arrived, or did not.
    PacketSent(Packet, bool),
}

/// What the radio does later by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Timed {
    /// The end of a connection attempt.
    Connect,
    ScanDone,
    Sent(Side),
    Event(Event),
    /// No other radio said that it took the packet.
    Unanswered(Packet),
    /// An ESP-NOW packet for all left.
    ToAll(Packet),
    /// The access point's first beacon with its present settings.
    Beacon,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Link {
    #[default]
    Off,
    Connecting,
    /// Asked this access point of the circuit to let it in.
    Asked(Found),
    /// On this network, whatever the settings say since.
    Connected(Found),
}

#[derive(Debug, Clone)]
pub(crate) struct Radio {
    /// The devices its access point takes at most (the header's ESP_WIFI_MAX_CONN_NUM).
    most: usize,
    /// The network a station finds, kept across resets.
    pub(crate) network: Option<Network>,
    /// How long after its settings an access point sends its first beacon, by which other
    /// devices find it.
    pub(crate) beacon: Ticks,
    /// The station's address; the access point's is the next one (ESP-IDF, "MAC
    /// Address").
    pub(crate) mac: [u8; 6],
    /// The access points of the circuit's other radios.
    near: Vec<Found>,
    /// What the network outside does, at its times: not yet looked at.
    incoming: VecDeque<(Ticks, NetworkInput)>,
    /// What the part did, for the network outside, in time order; a frame still leaving
    /// has a time to come.
    outgoing: VecDeque<(Ticks, NetworkOutput)>,
    state: State,
}

/// What a reset clears.
#[derive(Debug, Clone, Default)]
struct State {
    initialized: bool,
    started: bool,
    mode: u32,
    /// Which interfaces run.
    station_up: bool,
    ap_up: bool,
    station: StationConfig,
    ap: ApConfig,
    channel: u8,
    link: Link,
    scanning: bool,
    scan_for: Option<Vec<u8>>,
    found: VecDeque<Found>,
    /// Whether others know of the access point.
    announced: bool,
    /// The devices on the access point, by their association number, from 1.
    devices: Vec<Option<[u8; 6]>>,
    /// Those of them that are other radios of the circuit.
    by_air: Vec<[u8; 6]>,
    now: Option<Now>,
    timed: Vec<(Ticks, Timed)>,
    ready: VecDeque<Ready>,
    /// When the frames given so far have left.
    busy: Ticks,
}

impl State {
    fn check(&self, started: bool) -> Call {
        match (self.initialized, self.started) {
            (false, _) => Err(err::NOT_INIT),
            (_, false) if started => Err(err::NOT_STARTED),
            _ => Ok(()),
        }
    }

    fn up(&self, side: Side) -> bool {
        match side {
            Side::Station => self.station_up,
            Side::AccessPoint => self.ap_up,
        }
    }

    fn device(&self, mac: [u8; 6]) -> Option<usize> {
        self.devices.iter().position(|d| *d == Some(mac))
    }

    fn later(&mut self, at: Ticks, what: Timed) {
        let k = self.timed.partition_point(|(t, _)| *t <= at);
        self.timed.insert(k, (at, what));
    }

    /// The station, connected or trying, stops being so: how it was.
    fn leave(&mut self) -> Link {
        self.timed.retain(|(_, what)| *what != Timed::Connect);
        std::mem::take(&mut self.link)
    }

    /// A frame for the program, unless too many wait.
    fn arrived(&mut self, side: Side, bytes: Vec<u8>) {
        let waiting = self.ready.iter().filter(|r| matches!(r, Ready::Frame(..)));
        if fits(bytes.len()) && waiting.count() < BUFFERS {
            self.ready.push_back(Ready::Frame(side, bytes));
        }
    }

    /// The events about `side` not handed over yet, in order, taken.
    fn waiting(&mut self, side: Side) -> Vec<Event> {
        let mut events = Vec::new();
        self.ready.retain(|r| match r {
            Ready::Event(e) if e.side() == side => {
                events.push(e.clone());
                false
            }
            _ => true,
        });
        self.timed.retain(|(_, what)| match what {
            Timed::Event(e) if e.side() == side => {
                events.push(e.clone());
                false
            }
            _ => true,
        });
        events
    }
}

/// The event of a station that leaves the network `ssid` by itself.
fn left(ssid: Vec<u8>, bssid: [u8; 6]) -> Event {
    Event::StationDisconnected {
        ssid,
        bssid,
        reason: REASON_ASSOC_LEAVE,
    }
}

fn text(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

impl Radio {
    /// A radio that is off, whose access point takes `most` devices.
    pub(crate) fn new(most: usize) -> Self {
        Radio {
            most,
            network: None,
            beacon: 0,
            mac: [0; 6],
            near: Vec::new(),
            incoming: VecDeque::new(),
            outgoing: VecDeque::new(),
            state: State::default(),
        }
    }

    /// The network outside does `input` at `at`.
    pub(crate) fn receive(&mut self, at: Ticks, input: NetworkInput) {
        let k = self.incoming.partition_point(|(t, _)| *t <= at);
        self.incoming.insert(k, (at, input));
    }

    fn tell(&mut self, at: Ticks, what: NetworkOutput) {
        let k = self.outgoing.partition_point(|(t, _)| *t <= at);
        self.outgoing.insert(k, (at, what));
    }

    /// Brings the state up to `now`: what the radio had to do by then, and what the
    /// network outside did, each at its time.
    pub(crate) fn settle(&mut self, now: Ticks) {
        loop {
            let own = self.state.timed.first().map(|(t, _)| *t);
            let given = self.incoming.front().map(|(t, _)| *t);
            let first = own.into_iter().chain(given).min();
            if first.is_none_or(|t| t > now) {
                return;
            }
            if own == first {
                let (at, what) = self.state.timed.remove(0);
                self.due(at, what);
            } else if let Some((at, input)) = self.incoming.pop_front() {
                self.given(at, input);
            }
        }
    }

    fn due(&mut self, at: Ticks, what: Timed) {
        let ready = match what {
            Timed::Connect => match &self.state.link {
                Link::Asked(found) => {
                    let bssid = found.bssid;
                    self.state.link = Link::Off;
                    Ready::Event(Event::StationDisconnected {
                        bssid,
                        ssid: self.state.station.ssid.clone(),
                        reason: REASON_NO_AP_FOUND,
                    })
                }
                _ => match self.near_one() {
                    Some(Ok(found)) => {
                        // It answers, or it is gone.
                        self.tell(
                            at,
                            NetworkOutput::Air(Air::Join {
                                from: self.mac,
                                to: found.bssid,
                                password: self.state.station.password.clone(),
                            }),
                        );
                        self.state.link = Link::Asked(found);
                        self.state.later(at + ANSWER, Timed::Connect);
                        return;
                    }
                    Some(Err(reason)) => {
                        self.state.link = Link::Off;
                        Ready::Event(Event::StationDisconnected {
                            bssid: BSSID,
                            ssid: self.state.station.ssid.clone(),
                            reason,
                        })
                    }
                    None => Ready::Event(self.connected(at)),
                },
            },
            Timed::ScanDone => {
                self.state.scanning = false;
                self.state.found = self.scan();
                let found = self.state.found.len() as u8;
                Ready::Event(Event::ScanDone { found })
            }
            Timed::Beacon => return self.announce(at),
            Timed::Sent(side) => Ready::Sent(side, true),
            Timed::Event(event) => Ready::Event(event),
            Timed::Unanswered(packet) => {
                if let Some(now) = &mut self.state.now {
                    // The oldest of those that are the same.
                    if let Some(k) = now.waiting.iter().position(|w| *w == packet) {
                        now.waiting.remove(k);
                    }
                }
                Ready::PacketSent(packet, false)
            }
            Timed::ToAll(packet) => Ready::PacketSent(packet, true),
        };
        self.state.ready.push_back(ready);
    }

    /// The access points a scan finds.
    fn scan(&self) -> VecDeque<Found> {
        let wanted = self.state.scan_for.as_ref();
        let found = match &self.network {
            Some(network) => self.outside(
                network.name.clone().into_bytes(),
                match network.password {
                    Some(_) => AUTH_WPA2_PSK,
                    None => AUTH_OPEN,
                },
            ),
            None => self.any(wanted),
        };
        // The circuit's access points hide one outside of the same name, which a program
        // could not tell from them.
        let near = self.near.iter().any(|n| n.ssid == found.ssid);
        self.near
            .iter()
            .cloned()
            .chain((!near).then_some(found))
            .filter(|f| wanted.is_none_or(|w| *w == f.ssid))
            .collect()
    }

    /// The access point outside the circuit.
    fn outside(&self, ssid: Vec<u8>, authmode: u32) -> Found {
        Found {
            ssid,
            authmode,
            bssid: BSSID,
            channel: self.state.channel,
        }
    }

    /// The network that takes any name and password, as the program looks for it.
    fn any(&self, wanted: Option<&Vec<u8>>) -> Found {
        let config = &self.state.station;
        let ssid = match wanted {
            Some(name) => name.clone(),
            None if !config.ssid.is_empty() => config.ssid.clone(),
            None => ANY_NAME.to_vec(),
        };
        let authmode = if config.password.is_empty() {
            AUTH_OPEN
        } else {
            AUTH_WPA2_PSK.max(config.threshold)
        };
        self.outside(ssid, authmode)
    }

    /// The access point of the circuit the station is to join, if there is one of that
    /// name, or why it does not ask it: by the reasons of [`Radio::connected`].
    fn near_one(&self) -> Option<Result<Found, u8>> {
        let config = &self.state.station;
        let found = self.near.iter().find(|n| n.ssid == config.ssid)?;
        Some(if found.authmode < config.threshold {
            Err(REASON_AUTHMODE_THRESHOLD)
        } else if (found.authmode == AUTH_OPEN) != config.password.is_empty() {
            Err(REASON_INCOMPATIBLE_SECURITY)
        } else {
            Ok(found.clone())
        })
    }

    /// The end of a connection attempt. The reasons are the guide's "Wi-Fi Reason Code":
    /// 201 for no such network, 204 for a wrong password, 210 for a station and a network
    /// of which only one uses a password, 211 for a network below the station's threshold
    /// (the codes are listed "in increasing order of importance": 211 before 210).
    fn connected(&mut self, at: Ticks) -> Event {
        let config = self.state.station.clone();
        let found = match &self.network {
            None => Ok(self.any(Some(&config.ssid))),
            Some(network) if network.name.as_bytes() != config.ssid => Err(REASON_NO_AP_FOUND),
            Some(network) => {
                let security = match network.password {
                    Some(_) => AUTH_WPA2_PSK,
                    None => AUTH_OPEN,
                };
                let password = network.password.as_deref().unwrap_or_default();
                if security < config.threshold {
                    Err(REASON_AUTHMODE_THRESHOLD)
                } else if password.is_empty() != config.password.is_empty() {
                    Err(REASON_INCOMPATIBLE_SECURITY)
                } else if password.as_bytes() != config.password {
                    Err(REASON_HANDSHAKE_TIMEOUT)
                } else {
                    Ok(self.outside(config.ssid.clone(), security))
                }
            }
        };
        match found {
            Ok(found) => {
                self.state.link = Link::Connected(found.clone());
                let name = text(&found.ssid);
                self.tell(at, NetworkOutput::Connected { name });
                Event::StationConnected(found)
            }
            Err(reason) => {
                self.state.link = Link::Off;
                Event::StationDisconnected {
                    bssid: BSSID,
                    ssid: config.ssid,
                    reason,
                }
            }
        }
    }

    fn given(&mut self, at: Ticks, input: NetworkInput) {
        match input {
            NetworkInput::Join { mac, password } => {
                match self.join(mac, password.as_deref().map(str::as_bytes)) {
                    Ok(aid) => {
                        self.state
                            .ready
                            .push_back(Ready::Event(Event::ApJoined { mac, aid }));
                        self.tell(at, NetworkOutput::Joined { mac });
                    }
                    Err(why) => self.tell(at, NetworkOutput::Refused { mac, why }),
                }
            }
            NetworkInput::Around { name, password } => {
                self.network = name.map(|name| Network { name, password });
            }
            NetworkInput::Leave { mac } => {
                self.device_left(mac, REASON_ASSOC_LEAVE);
            }
            NetworkInput::Air(air) => self.heard(at, air),
            NetworkInput::Frame { side, bytes } => {
                let s = &mut self.state;
                // From a device not on the access point, or with the station on no
                // network, the driver hands over nothing.
                let from: Option<[u8; 6]> = bytes.get(6..12).and_then(|b| b.try_into().ok());
                match (side, from) {
                    (Side::Station, _) => {
                        if matches!(&s.link, Link::Connected(f) if f.bssid == BSSID) {
                            s.arrived(side, bytes);
                        }
                    }
                    (Side::AccessPoint, Some(mac)) if s.device(mac).is_some() => {
                        self.pass_on(at, mac, bytes);
                    }
                    (Side::AccessPoint, _) => {}
                }
            }
        }
    }

    /// The access point's address.
    pub(crate) fn ap_mac(&self) -> [u8; 6] {
        let mut mac = self.mac;
        mac[5] = mac[5].wrapping_add(1);
        mac
    }

    /// The address of an interface.
    pub(crate) fn address(&self, side: Side) -> [u8; 6] {
        match side {
            Side::Station => self.mac,
            Side::AccessPoint => self.ap_mac(),
        }
    }

    fn device_left(&mut self, mac: [u8; 6], reason: u8) {
        if let Some(k) = self.state.device(mac) {
            self.state.devices[k] = None;
            self.state.by_air.retain(|m| *m != mac);
            self.state.ready.push_back(Ready::Event(Event::ApLeft {
                mac,
                aid: k as u8 + 1,
                reason,
            }));
        }
    }

    /// The access point takes a frame of the device `from`: for the program, for another
    /// device on it, or for all.
    fn pass_on(&mut self, at: Ticks, from: [u8; 6], bytes: Vec<u8>) {
        if !fits(bytes.len()) {
            return;
        }
        let to: [u8; 6] = std::array::from_fn(|k| bytes[k]);
        let all = to[0] & 1 != 0;
        for mac in self.state.by_air.clone() {
            if mac != from && (all || mac == to) {
                self.send_air(at, mac, bytes.clone());
            }
        }
        let outside = |s: &State, mac| s.device(mac).is_some() && !s.by_air.contains(&mac);
        if outside(&self.state, to) && to != from {
            let side = Side::AccessPoint;
            self.tell(at, NetworkOutput::Frame { side, bytes });
        } else if self.state.device(to).is_none() {
            self.state.arrived(Side::AccessPoint, bytes);
        }
    }

    /// The access point sends a frame to a device of the circuit.
    fn send_air(&mut self, at: Ticks, to: [u8; 6], bytes: Vec<u8>) {
        let from = self.ap_mac();
        self.tell(at, NetworkOutput::Air(Air::Frame { from, to, bytes }));
    }

    /// What another radio of the circuit sent.
    fn heard(&mut self, at: Ticks, air: Air) {
        match air {
            Air::AccessPoint {
                mac,
                name,
                security,
                channel,
            } => {
                self.near.retain(|n| n.bssid != mac);
                self.near.push(Found {
                    ssid: name,
                    authmode: security.into(),
                    bssid: mac,
                    channel,
                });
            }
            Air::AccessPointOff { mac } => {
                self.near.retain(|n| n.bssid != mac);
                self.put_out(mac, REASON_BEACON_TIMEOUT);
            }
            Air::Join { from, to, password } if to == self.ap_mac() && self.state.ap_up => {
                let reason = match self.join(from, Some(&password)) {
                    Ok(aid) => {
                        if !self.state.by_air.contains(&from) {
                            self.state.by_air.push(from);
                        }
                        let joined = Event::ApJoined { mac: from, aid };
                        self.state.ready.push_back(Ready::Event(joined));
                        0
                    }
                    Err(why) if why.contains("password") => REASON_HANDSHAKE_TIMEOUT,
                    Err(_) => REASON_ASSOC_TOOMANY,
                };
                let answer = Air::Joined {
                    from: to,
                    to: from,
                    reason,
                };
                self.tell(at, NetworkOutput::Air(answer));
            }
            Air::Joined { from, to, reason } if to == self.mac => {
                let Link::Asked(found) = &self.state.link else {
                    return;
                };
                if found.bssid != from {
                    return;
                }
                let found = found.clone();
                self.state.timed.retain(|(_, w)| *w != Timed::Connect);
                let event = if reason == 0 {
                    self.state.channel = found.channel;
                    self.state.link = Link::Connected(found.clone());
                    Event::StationConnected(found)
                } else {
                    self.state.link = Link::Off;
                    Event::StationDisconnected {
                        bssid: found.bssid,
                        ssid: found.ssid,
                        reason,
                    }
                };
                self.state.ready.push_back(Ready::Event(event));
            }
            Air::Left { from, to, reason } => {
                if to == self.ap_mac() {
                    self.device_left(from, reason);
                } else if to == self.mac {
                    self.put_out(from, reason);
                }
            }
            Air::Frame { from, to, bytes } => {
                if to == self.ap_mac() && self.state.by_air.contains(&from) {
                    self.pass_on(at, from, bytes);
                } else if to == self.mac
                    && matches!(&self.state.link, Link::Connected(f) if f.bssid == from)
                {
                    self.state.arrived(Side::Station, bytes);
                }
            }
            Air::EspNow {
                from,
                to,
                channel,
                keys,
                bytes,
            } => {
                let side = [Side::Station, Side::AccessPoint]
                    .into_iter()
                    .find(|&s| self.state.up(s) && (to == ALL || to == self.address(s)));
                if side.is_none() || channel != self.state.channel {
                    return;
                }
                // The radio says that a packet arrived before anyone looks inside.
                if to != ALL {
                    let taken = Air::EspNowTaken { from: to, to: from };
                    self.tell(at, NetworkOutput::Air(taken));
                }
                let Some(now) = &self.state.now else { return };
                let mine = now.peers.iter().find(|p| p.mac == from && p.encrypt);
                if keys.is_some() && keys != mine.map(|p| (now.primary, p.key)) {
                    return;
                }
                // The driver has no room for more than its buffers hold: lost (as a frame is).
                let ready = &mut self.state.ready;
                let packets = ready.iter().filter(|r| matches!(r, Ready::Packet(_)));
                if packets.count() < BUFFERS {
                    ready.push_back(Ready::Packet(Packet { from, to, bytes }));
                }
            }
            Air::EspNowTaken { from, to } => {
                let Some(now) = &mut self.state.now else {
                    return;
                };
                let first = now
                    .waiting
                    .iter()
                    .position(|w| w.to == from && w.from == to);
                if let Some(k) = first {
                    let packet = now.waiting.remove(k);
                    let lost = Timed::Unanswered(packet.clone());
                    let timed = &mut self.state.timed;
                    if let Some(k) = timed.iter().position(|(_, w)| *w == lost) {
                        timed.remove(k);
                    }
                    self.state.ready.push_back(Ready::PacketSent(packet, true));
                }
            }
            Air::Join { .. } | Air::Joined { .. } | Air::Bluetooth(_) => {}
        }
    }

    /// The access point `bssid` of the circuit put the station out, or is gone.
    fn put_out(&mut self, bssid: [u8; 6], reason: u8) {
        if matches!(&self.state.link, Link::Connected(f) if f.bssid == bssid)
            && let Link::Connected(found) = self.state.leave()
        {
            self.state
                .ready
                .push_back(Ready::Event(Event::StationDisconnected {
                    bssid,
                    ssid: found.ssid,
                    reason,
                }));
        }
    }

    /// A device joins the access point: its association number, or why not.
    fn join(&mut self, mac: [u8; 6], password: Option<&[u8]>) -> Result<u8, String> {
        let s = &mut self.state;
        if !s.ap_up {
            return Err("the access point is off".into());
        }
        if s.ap.authmode != AUTH_OPEN {
            let Some(password) = password else {
                return Err("it needs a password".into());
            };
            if password != s.ap.password {
                s.ready
                    .push_back(Ready::Event(Event::ApWrongPassword { mac }));
                return Err("the password is wrong".into());
            }
        }
        if let Some(k) = s.device(mac) {
            return Ok(k as u8 + 1);
        }
        let most = usize::from(s.ap.max_connection).min(s.devices.len());
        let Some(k) = s.devices[..most].iter().position(Option::is_none) else {
            return Err(format!("it takes no more than {most} devices"));
        };
        s.devices[k] = Some(mac);
        Ok(k as u8 + 1)
    }

    /// Pushes what the part did up to `now`.
    pub(crate) fn take(&mut self, now: Ticks, out: &mut Vec<(Ticks, NetworkOutput)>) {
        self.settle(now);
        while self.outgoing.front().is_some_and(|(t, _)| *t <= now) {
            out.extend(self.outgoing.pop_front());
        }
    }

    /// What waits for the interrupt, taken.
    pub(crate) fn take_ready(&mut self) -> VecDeque<Ready> {
        std::mem::take(&mut self.state.ready)
    }

    /// The first thing that waits, taken.
    pub(crate) fn take_first(&mut self) -> Option<Ready> {
        self.state.ready.pop_front()
    }

    /// When the driver's interrupt has something to do: now or before, if something
    /// waits. Never before the driver runs.
    pub(crate) fn next(&self) -> Option<Ticks> {
        if !self.state.initialized {
            return None;
        }
        if !self.state.ready.is_empty() {
            return Some(0);
        }
        let own = self.state.timed.first().map(|(t, _)| *t);
        let given = self.incoming.front().map(|(t, _)| *t);
        own.into_iter().chain(given).min()
    }

    /// Off from `now`, by a reset: what it did up to then stays done.
    pub(crate) fn power_off(&mut self, now: Ticks) {
        self.settle(now);
        self.outgoing.retain(|(t, _)| *t <= now);
        if let Link::Connected(found) = self.state.leave() {
            self.gone(now, &found);
        }
        if self.state.ap_up {
            self.ap_gone(now);
        }
        self.state = State::default();
    }

    // The driver's functions, at `now`, the state settled up to it.

    pub(crate) fn init(&mut self) {
        if !self.state.initialized {
            // "The default mode is station mode" (esp_wifi_set_mode's header).
            self.state.initialized = true;
            self.state.mode = STATION;
            self.state.channel = 1;
            self.state.devices = vec![None; self.most];
        }
    }

    pub(crate) fn deinit(&mut self) -> Call {
        self.state.check(false)?;
        if self.state.started {
            return Err(err::NOT_STOPPED);
        }
        self.state = State::default();
        Ok(())
    }

    pub(crate) fn initialized(&self) -> Call {
        self.state.check(false)
    }

    pub(crate) fn started(&self) -> Call {
        self.state.check(true)
    }

    pub(crate) fn mode(&self) -> u32 {
        self.state.mode
    }

    pub(crate) fn channel(&self) -> u8 {
        self.state.channel
    }

    pub(crate) fn set_channel(&mut self, channel: u8) -> Call {
        self.state.check(true)?;
        if !(1..=14).contains(&channel) {
            return Err(err::INVALID_ARG);
        }
        self.state.channel = channel;
        Ok(())
    }

    /// Sets the mode; the events of the interfaces it starts and stops, if the driver
    /// was started.
    pub(crate) fn set_mode(&mut self, now: Ticks, mode: u32) -> Result<Vec<Event>, u32> {
        self.state.check(false)?;
        if mode > STATION | ACCESS_POINT {
            return Err(err::INVALID_ARG);
        }
        self.state.mode = mode;
        Ok(self.interfaces(now))
    }

    pub(crate) fn start(&mut self, now: Ticks) -> Result<Vec<Event>, u32> {
        self.state.check(false)?;
        self.state.started = true;
        Ok(self.interfaces(now))
    }

    pub(crate) fn stop(&mut self, now: Ticks) -> Result<Vec<Event>, u32> {
        self.state.check(false)?;
        self.state.started = false;
        Ok(self.interfaces(now))
    }

    /// Starts and stops the interfaces as the mode says: their events (the guide's
    /// "Wi-Fi Event Description"), the station's first. One that stops first gives the
    /// events the interrupt has not handed over yet, so that its stop is its last.
    fn interfaces(&mut self, now: Ticks) -> Vec<Event> {
        let mut events = Vec::new();
        let wanted = |s: &State, bit| s.started && s.mode & bit != 0;
        let up = wanted(&self.state, STATION);
        if up != std::mem::replace(&mut self.state.station_up, up) {
            if up {
                events.push(Event::StationStart);
            } else {
                let link = self.state.leave();
                self.drop_frames(now, Side::Station);
                self.state.scanning = false;
                self.state
                    .timed
                    .retain(|(_, what)| *what != Timed::ScanDone);
                events.extend(self.state.waiting(Side::Station));
                // "When esp_wifi_disconnect() or esp_wifi_stop() is called and the
                // station is already connected to the AP".
                if let Link::Connected(network) = link {
                    self.gone(now, &network);
                    events.push(left(network.ssid, network.bssid));
                }
                events.push(Event::StationStop);
            }
        }
        let up = wanted(&self.state, ACCESS_POINT);
        if up != std::mem::replace(&mut self.state.ap_up, up) {
            if up {
                events.push(Event::ApStart);
                self.beacon(now);
            } else {
                self.drop_frames(now, Side::AccessPoint);
                events.extend(self.state.waiting(Side::AccessPoint));
                self.state.devices = vec![None; self.most];
                self.state.by_air.clear();
                events.push(Event::ApStop);
                self.ap_gone(now);
            }
        }
        events
    }

    /// The station is off this network from now on: it tells whose it is.
    fn gone(&mut self, now: Ticks, network: &Found) {
        if network.bssid == BSSID {
            self.tell(now, NetworkOutput::Disconnected);
        } else {
            let left = Air::Left {
                from: self.mac,
                to: network.bssid,
                reason: REASON_ASSOC_LEAVE,
            };
            self.tell(now, NetworkOutput::Air(left));
        }
    }

    fn ap_gone(&mut self, now: Ticks) {
        self.state.timed.retain(|(_, what)| *what != Timed::Beacon);
        if !std::mem::take(&mut self.state.announced) {
            return;
        }
        self.tell(now, NetworkOutput::AccessPointStopped);
        let mac = self.ap_mac();
        self.tell(now, NetworkOutput::Air(Air::AccessPointOff { mac }));
    }

    /// The access point has new settings: others learn them from its next beacon.
    fn beacon(&mut self, now: Ticks) {
        self.state.timed.retain(|(_, what)| *what != Timed::Beacon);
        if self.beacon == 0 {
            self.announce(now);
        } else {
            self.state.later(now + self.beacon, Timed::Beacon);
        }
    }

    fn announce(&mut self, now: Ticks) {
        self.state.announced = true;
        let ap = &self.state.ap;
        let air = Air::AccessPoint {
            mac: self.ap_mac(),
            name: ap.ssid.clone(),
            security: ap.authmode as u8,
            channel: self.state.channel,
        };
        let what = NetworkOutput::AccessPoint {
            name: text(&ap.ssid),
            password: ap.authmode != AUTH_OPEN,
        };
        self.tell(now, what);
        self.tell(now, NetworkOutput::Air(air));
    }

    /// The frames of `side` that have not left by `now` never do, and those received and
    /// not handed over are lost.
    fn drop_frames(&mut self, now: Ticks, side: Side) {
        self.outgoing.retain(|(t, what)| {
            *t <= now || !matches!(what, NetworkOutput::Frame { side: s, .. } if *s == side)
        });
        let s = &mut self.state;
        let before = s.timed.len();
        s.timed.retain(|(_, what)| *what != Timed::Sent(side));
        s.ready
            .retain(|r| !matches!(r, Ready::Frame(s, _) if *s == side));
        for _ in s.timed.len()..before {
            s.ready.push_back(Ready::Sent(side, false));
        }
        // The air is free once those that still leave have left.
        let leaving = s.timed.iter().rev();
        let mut leaving = leaving.filter(|(_, what)| matches!(what, Timed::Sent(_)));
        s.busy = leaving.next().map_or(0, |(t, _)| *t);
    }

    pub(crate) fn set_station(&mut self, config: StationConfig) -> Call {
        self.state.check(false)?;
        if self.state.mode & STATION == 0 {
            return Err(err::MODE);
        }
        if self.trying() {
            return Err(err::STATE);
        }
        self.keep_station(config);
        Ok(())
    }

    /// The station's settings, from the program or as they were saved.
    pub(crate) fn keep_station(&mut self, mut config: StationConfig) {
        // The header's wifi_scan_threshold_t: "In case this value is not set and password
        // is set as per WPA2 standards(password len >= 8), it will be defaulted to WPA2".
        if config.threshold == AUTH_OPEN && config.password.len() >= 8 {
            config.threshold = AUTH_WPA2_PSK;
        }
        self.state.station = config;
    }

    /// The access point's settings as they were saved.
    pub(crate) fn keep_ap(&mut self, config: ApConfig) {
        if config.channel != 0 {
            self.state.channel = config.channel;
        }
        self.state.ap = config;
    }

    pub(crate) fn set_ap(&mut self, now: Ticks, config: ApConfig) -> Call {
        self.state.check(false)?;
        if self.state.mode & ACCESS_POINT == 0 {
            return Err(err::MODE);
        }
        // "Do not support AUTH_WEP, AUTH_WAPI_PSK and AUTH_OWE in soft-AP mode", and the
        // header's channels.
        let mode = config.authmode;
        if mode == AUTH_WEP || mode > AUTH_WPA2_WPA3_PSK || config.channel > 14 {
            return Err(err::INVALID_ARG);
        }
        // A WPA passphrase has 8 to 63 characters (IEEE 802.11-2016, J.4.1); 64 hold a
        // key in hexadecimal.
        if mode != AUTH_OPEN && config.password.len() < 8 {
            return Err(err::PASSWORD);
        }
        if config.channel != 0 {
            self.state.channel = config.channel;
        }
        let old = std::mem::replace(&mut self.state.ap, config);
        let new = &self.state.ap;
        if old == *new || !self.state.ap_up {
            return Ok(());
        }
        // Another network than the one its devices joined.
        if (&old.ssid, old.authmode, &old.password) != (&new.ssid, new.authmode, &new.password) {
            for mac in self.devices() {
                self.device_left(mac, REASON_ASSOC_LEAVE);
            }
        }
        self.beacon(now);
        Ok(())
    }

    /// Whether a connection attempt is under way.
    fn trying(&self) -> bool {
        matches!(self.state.link, Link::Connecting | Link::Asked(_))
    }

    /// Whether a scan is under way.
    pub(crate) fn scanning(&self) -> bool {
        self.state.scanning
    }

    /// The devices on the access point.
    pub(crate) fn devices(&self) -> Vec<[u8; 6]> {
        self.state.devices.iter().flatten().copied().collect()
    }

    /// The association number of a device on it.
    pub(crate) fn number_of(&self, mac: [u8; 6]) -> Option<u16> {
        self.state.device(mac).map(|k| k as u16 + 1)
    }

    pub(crate) fn connect(&mut self, now: Ticks) -> Call {
        self.state.check(true)?;
        if !self.state.station_up {
            return Err(err::MODE);
        }
        if self.state.station.ssid.is_empty() {
            return Err(err::SSID);
        }
        // Connected or trying: the program must disconnect first (the header's
        // attention 2 of esp_wifi_connect).
        if self.state.link != Link::Off {
            return Err(err::CONN);
        }
        // "If device is scanning and connecting at the same time, it will abort scanning"
        // (the header's attention 3): as a scan stopped (assumed).
        self.end_scan(now);
        self.state.link = Link::Connecting;
        self.state.later(now + CONNECT, Timed::Connect);
        Ok(())
    }

    pub(crate) fn disconnect(&mut self, now: Ticks) -> Call {
        self.state.check(true)?;
        let (ssid, bssid) = match self.state.leave() {
            Link::Off => return Ok(()),
            Link::Connecting | Link::Asked(_) => (self.state.station.ssid.clone(), BSSID),
            Link::Connected(network) => {
                self.gone(now, &network);
                (network.ssid, network.bssid)
            }
        };
        self.drop_frames(now, Side::Station);
        self.state
            .later(now + SOON, Timed::Event(left(ssid, bssid)));
        Ok(())
    }

    pub(crate) fn start_scan(&mut self, now: Ticks, name: Option<Vec<u8>>) -> Call {
        self.state.check(true)?;
        if !self.state.station_up {
            return Err(err::MODE);
        }
        if self.trying() {
            return Err(err::STATE);
        }
        self.end_scan(now);
        self.state.scanning = true;
        self.state.found.clear();
        self.state.scan_for = name;
        self.state.later(now + SCAN, Timed::ScanDone);
        Ok(())
    }

    pub(crate) fn stop_scan(&mut self, now: Ticks) -> Call {
        self.state.check(true)?;
        if self.trying() {
            return Err(err::STATE);
        }
        self.end_scan(now);
        Ok(())
    }

    /// Ends a scan under way, with its event (the guide's WIFI_EVENT_SCAN_DONE: stopped,
    /// or overridden by a new one).
    fn end_scan(&mut self, now: Ticks) {
        if std::mem::take(&mut self.state.scanning) {
            let s = &mut self.state;
            s.timed.retain(|(_, what)| *what != Timed::ScanDone);
            let done = Event::ScanDone { found: 0 };
            s.later(now + SOON, Timed::Event(done));
        }
    }

    /// The access points found and not read yet.
    pub(crate) fn found(&mut self) -> &mut VecDeque<Found> {
        &mut self.state.found
    }

    /// The network the station is on.
    pub(crate) fn joined(&self) -> Result<Found, u32> {
        if !self.state.station_up {
            return Err(err::CONN);
        }
        match &self.state.link {
            Link::Connected(network) => Ok(network.clone()),
            _ => Err(err::NOT_CONNECT),
        }
    }

    /// Whether `esp_wifi_internal_tx` takes a frame of `len` bytes for `side`.
    pub(crate) fn can_send(&self, side: Side, len: usize) -> Call {
        self.state.check(true)?;
        if !self.state.up(side) {
            return Err(err::CONN);
        }
        if side == Side::Station && !matches!(self.state.link, Link::Connected(_)) {
            return Err(err::NOT_ASSOC);
        }
        if !fits(len) {
            return Err(err::INVALID_ARG);
        }
        let waiting = self.state.timed.iter();
        let waiting = waiting.filter(|(_, what)| matches!(what, Timed::Sent(_)));
        if waiting.count() >= BUFFERS {
            return Err(err::NO_MEM);
        }
        Ok(())
    }

    /// Sends a frame it takes: it leaves after those before it.
    pub(crate) fn send(&mut self, now: Ticks, side: Side, bytes: Vec<u8>) {
        let at = self.state.busy.max(now) + FRAME;
        self.state.busy = at;
        self.state.later(at, Timed::Sent(side));
        let to: [u8; 6] = std::array::from_fn(|k| bytes[k]);
        match side {
            Side::Station => {
                if let Link::Connected(found) = &self.state.link
                    && found.bssid != BSSID
                {
                    let (from, to) = (self.mac, found.bssid);
                    self.tell(at, NetworkOutput::Air(Air::Frame { from, to, bytes }));
                    return;
                }
            }
            Side::AccessPoint => {
                let all = to[0] & 1 != 0;
                for mac in self.state.by_air.clone() {
                    if all || mac == to {
                        self.send_air(at, mac, bytes.clone());
                    }
                }
                if self.state.by_air.contains(&to) {
                    return;
                }
            }
        }
        self.tell(at, NetworkOutput::Frame { side, bytes });
    }

    // ESP-NOW (ESP-IDF v5.5.5's esp_now.h and its guide, "ESP-NOW").

    pub(crate) fn now_init(&mut self) -> Call {
        self.state.check(false)?;
        self.state.now.get_or_insert_default();
        Ok(())
    }

    pub(crate) fn now_deinit(&mut self) {
        self.state.now = None;
        self.state
            .timed
            .retain(|(_, w)| !matches!(w, Timed::Unanswered(_) | Timed::ToAll(_)));
        self.state
            .ready
            .retain(|r| !matches!(r, Ready::Packet(_) | Ready::PacketSent(..)));
    }

    fn now(&mut self) -> Result<&mut Now, u32> {
        self.state.now.as_mut().ok_or(err::now::NOT_INIT)
    }

    pub(crate) fn now_key(&mut self, key: [u8; 16]) -> Call {
        self.now()?.primary = key;
        Ok(())
    }

    pub(crate) fn peers(&mut self) -> Result<&[Peer], u32> {
        Ok(&self.now()?.peers)
    }

    /// Adds a peer, or, with `there`, changes the one of its address.
    pub(crate) fn set_peer(&mut self, peer: Peer, there: bool) -> Call {
        let now = self.now()?;
        let k = now.peers.iter().position(|p| p.mac == peer.mac);
        match (k, there) {
            (Some(_), false) => return Err(err::now::EXIST),
            (None, true) => return Err(err::now::NOT_FOUND),
            _ => {}
        }
        // "The channel of peer ... 0 to 14"; one for all cannot be encrypted (the guide).
        if peer.channel > 14 || (peer.encrypt && peer.mac[0] & 1 != 0) {
            return Err(err::now::ARG);
        }
        let others = now.peers.iter().filter(|p| p.mac != peer.mac);
        let secret = others.filter(|p| p.encrypt).count();
        if (k.is_none() && now.peers.len() >= PEERS) || (peer.encrypt && secret >= SECRET_PEERS) {
            return Err(err::now::FULL);
        }
        match k {
            Some(k) => now.peers[k] = peer,
            None => now.peers.push(peer),
        }
        Ok(())
    }

    pub(crate) fn remove_peer(&mut self, mac: [u8; 6]) -> Call {
        let now = self.now()?;
        let k = now.peers.iter().position(|p| p.mac == mac);
        now.peers.remove(k.ok_or(err::now::NOT_FOUND)?);
        Ok(())
    }

    /// Sends a packet to a peer, or to every one ("If peer_addr is NULL, send data to all
    /// of the peers that are added to the peer list").
    pub(crate) fn send_packet(&mut self, now: Ticks, to: Option<[u8; 6]>, bytes: &[u8]) -> Call {
        if bytes.is_empty() || bytes.len() > NOW_LONGEST {
            return Err(err::now::ARG);
        }
        let channel = self.state.channel;
        let peers = self.now()?.peers.clone();
        let chosen = peers.iter().filter(|p| to.is_none_or(|to| p.mac == to));
        let chosen: Vec<_> = chosen.collect();
        if chosen.is_empty() {
            return Err(err::now::NOT_FOUND);
        }
        for peer in &chosen {
            if !self.state.up(peer.side) {
                return Err(err::now::IF);
            }
            if ![0, channel].contains(&peer.channel) {
                return Err(err::now::CHAN);
            }
        }
        if self.now()?.waiting.len() + chosen.len() > BUFFERS {
            return Err(err::now::NO_MEM);
        }
        for peer in chosen {
            let at = self.state.busy.max(now) + FRAME;
            self.state.busy = at;
            let packet = Packet {
                from: self.address(peer.side),
                to: peer.mac,
                bytes: bytes.to_vec(),
            };
            let primary = self.now()?.primary;
            let air = Air::EspNow {
                from: packet.from,
                to: packet.to,
                channel,
                keys: peer.encrypt.then_some((primary, peer.key)),
                bytes: bytes.to_vec(),
            };
            self.tell(at, NetworkOutput::Air(air));
            if peer.mac[0] & 1 != 0 {
                self.state.later(at, Timed::ToAll(packet));
            } else {
                self.now()?.waiting.push(packet.clone());
                self.state.later(at + ANSWER, Timed::Unanswered(packet));
            }
        }
        Ok(())
    }
}

/// Whether a frame is as long as an Ethernet frame may be, from its header alone.
fn fits(len: usize) -> bool {
    (14..=LONGEST).contains(&len)
}

/// The header's numbers used here, with its names: `driver`'s tests compare them.
#[cfg(test)]
pub(crate) const NUMBERS: [(u32, &str); 15] = [
    (AUTH_OPEN, "wifi_auth_mode_t_WIFI_AUTH_OPEN"),
    (AUTH_WEP, "wifi_auth_mode_t_WIFI_AUTH_WEP"),
    (AUTH_WPA2_PSK, "wifi_auth_mode_t_WIFI_AUTH_WPA2_PSK"),
    (
        AUTH_WPA2_WPA3_PSK,
        "wifi_auth_mode_t_WIFI_AUTH_WPA2_WPA3_PSK",
    ),
    (
        REASON_ASSOC_LEAVE as u32,
        "wifi_err_reason_t_WIFI_REASON_ASSOC_LEAVE",
    ),
    (
        REASON_ASSOC_TOOMANY as u32,
        "wifi_err_reason_t_WIFI_REASON_ASSOC_TOOMANY",
    ),
    (
        REASON_BEACON_TIMEOUT as u32,
        "wifi_err_reason_t_WIFI_REASON_BEACON_TIMEOUT",
    ),
    (
        REASON_NO_AP_FOUND as u32,
        "wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND",
    ),
    (
        REASON_HANDSHAKE_TIMEOUT as u32,
        "wifi_err_reason_t_WIFI_REASON_HANDSHAKE_TIMEOUT",
    ),
    (
        REASON_INCOMPATIBLE_SECURITY as u32,
        "wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_W_COMPATIBLE_SECURITY",
    ),
    (
        REASON_AUTHMODE_THRESHOLD as u32,
        "wifi_err_reason_t_WIFI_REASON_NO_AP_FOUND_IN_AUTHMODE_THRESHOLD",
    ),
    (STATION, "wifi_mode_t_WIFI_MODE_STA"),
    (ACCESS_POINT, "wifi_mode_t_WIFI_MODE_AP"),
    (BUFFERS as u32, "CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM"),
    (BUFFERS as u32, "CONFIG_ESP_WIFI_DYNAMIC_RX_BUFFER_NUM"),
];

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Ticks = 1000 * US;
    const FIRST: [u8; 6] = [2, 0, 0, 0, 0, 0x10];
    const SECOND: [u8; 6] = [2, 0, 0, 0, 0, 0x20];

    /// Two radios near each other, both started: the first an access point called "here"
    /// with a password, the second a station.
    struct Two {
        radios: [Radio; 2],
        now: Ticks,
    }

    impl Two {
        fn new() -> Self {
            let mut radios = [Radio::new(4), Radio::new(4)];
            radios[0].mac = FIRST;
            radios[1].mac = SECOND;
            for (radio, mode) in radios.iter_mut().zip([ACCESS_POINT, STATION]) {
                radio.init();
                radio.set_mode(0, mode).unwrap();
            }
            let config = ApConfig {
                ssid: b"here".to_vec(),
                password: b"open sesame".to_vec(),
                authmode: AUTH_WPA2_PSK,
                channel: 6,
                max_connection: 4,
            };
            radios[0].set_ap(0, config).unwrap();
            for radio in &mut radios {
                radio.start(0).unwrap();
            }
            let mut two = Self { radios, now: 0 };
            two.wait(MS);
            two
        }

        /// Goes on for `time`, each hearing what the other sends: what waits for each
        /// program at the end.
        fn wait(&mut self, time: Ticks) -> [Vec<Ready>; 2] {
            for _ in 0..time.div_ceil(MS) {
                self.now += MS;
                for k in 0..2 {
                    let mut out = Vec::new();
                    self.radios[k].take(self.now, &mut out);
                    for (_, what) in out {
                        if let NetworkOutput::Air(air) = what {
                            self.radios[1 - k].receive(self.now, NetworkInput::Air(air));
                        }
                    }
                }
            }
            [0, 1].map(|k| {
                self.radios[k].settle(self.now);
                self.radios[k].take_ready().into()
            })
        }

        fn join(&mut self, password: &str) -> [Vec<Ready>; 2] {
            let config = StationConfig {
                ssid: b"here".to_vec(),
                password: password.into(),
                threshold: AUTH_OPEN,
            };
            self.radios[1].set_station(config).unwrap();
            self.radios[1].connect(self.now).unwrap();
            self.wait(200 * MS)
        }

        /// Both on the access point's channel, with ESP-NOW, the other as a peer.
        fn esp_now(&mut self, keys: [Option<[u8; 16]>; 2]) {
            self.radios[1].set_channel(6).unwrap();
            let others = [SECOND, self.radios[0].ap_mac()];
            let sides = [Side::AccessPoint, Side::Station];
            for k in 0..2 {
                self.radios[k].now_init().unwrap();
                let peer = Peer {
                    mac: others[k],
                    key: keys[k].unwrap_or_default(),
                    channel: 0,
                    side: sides[k],
                    encrypt: keys[k].is_some(),
                    private: 0,
                };
                self.radios[k].set_peer(peer, false).unwrap();
            }
        }

        /// The first sends "hi": whether it is told that it arrived, and what the second
        /// gets.
        fn hi(&mut self) -> (Vec<bool>, Vec<Vec<u8>>) {
            let to = Some(SECOND);
            self.radios[0].send_packet(self.now, to, b"hi").unwrap();
            let [first, second] = self.wait(100 * MS);
            let told = first.into_iter().filter_map(|r| match r {
                Ready::PacketSent(_, arrived) => Some(arrived),
                _ => None,
            });
            let got = second.into_iter().filter_map(|r| match r {
                Ready::Packet(p) => Some(p.bytes),
                _ => None,
            });
            (told.collect(), got.collect())
        }
    }

    // The access point's address is the station's with 1 more in its last byte (ESP-IDF
    // Programming Guide, "Miscellaneous System APIs", MAC Address).
    const POINT: [u8; 6] = [2, 0, 0, 0, 0, 0x11];

    #[test]
    fn a_board_joins_another_and_its_end_is_told() {
        let mut two = Two::new();
        let [point, station] = two.join("open sesame");
        let aid = 1;
        assert_eq!(point, [Ready::Event(Event::ApJoined { mac: SECOND, aid })]);
        let [Ready::Event(Event::StationConnected(found))] = &station[..] else {
            panic!("{station:?}");
        };
        assert_eq!((found.bssid, found.channel), (POINT, 6));
        assert_eq!(two.radios[1].channel(), 6);

        // The access point goes: the guide's 200, its beacons no longer come.
        two.radios[0].stop(two.now).unwrap();
        let [_, station] = two.wait(10 * MS);
        let gone = Event::StationDisconnected {
            ssid: b"here".to_vec(),
            reason: 200,
            bssid: POINT,
        };
        assert_eq!(station, [Ready::Event(gone)]);
    }

    #[test]
    fn a_wrong_password_is_told_to_both_boards() {
        let mut two = Two::new();
        let [point, station] = two.join("open barley");
        let wrong = Event::ApWrongPassword { mac: SECOND };
        assert_eq!(point, [Ready::Event(wrong)]);
        // The guide's 204: the handshake failed.
        let refused = Event::StationDisconnected {
            ssid: b"here".to_vec(),
            reason: 204,
            bssid: POINT,
        };
        assert_eq!(station, [Ready::Event(refused)]);
    }

    #[test]
    fn an_esp_now_packet_arrives_and_its_sender_is_told() {
        let mut two = Two::new();
        two.esp_now([None; 2]);
        assert_eq!(two.hi(), (vec![true], vec![b"hi".to_vec()]));
        // "peers must be on the same channel": else nobody answers.
        two.radios[1].set_channel(11).unwrap();
        assert_eq!(two.hi(), (vec![false], vec![]));
    }

    // Each packet has an answer of its own (the guide: the sending callback is called once
    // for each).
    #[test]
    fn of_two_equal_esp_now_packets_the_one_that_arrives_is_told_so() {
        let mut two = Two::new();
        two.esp_now([None; 2]);
        two.radios[1].set_channel(11).unwrap();
        let to = Some(SECOND);
        two.radios[0].send_packet(two.now, to, b"hi").unwrap();
        let [first, _] = two.wait(50 * MS);
        assert_eq!(first, []);
        // The receiver comes on as the second one leaves; the first one's time ends.
        two.radios[1].set_channel(6).unwrap();
        two.radios[0].send_packet(two.now, to, b"hi").unwrap();
        let mut told = Vec::new();
        for _ in 0..100 {
            let [first, _] = two.wait(MS);
            told.extend(first.into_iter().filter_map(|r| match r {
                Ready::PacketSent(_, arrived) => Some(arrived),
                _ => None,
            }));
        }
        told.sort_unstable();
        assert_eq!(told, [false, true]);
    }

    #[test]
    fn an_encrypted_esp_now_packet_needs_the_same_keys() {
        let mut two = Two::new();
        two.esp_now([Some([1; 16]); 2]);
        assert_eq!(two.hi().1, [b"hi"]);
        // The radio answers for a packet it cannot read, which its program never sees.
        for keys in [[Some([1; 16]), Some([2; 16])], [Some([1; 16]), None]] {
            let mut two = Two::new();
            two.esp_now(keys);
            assert_eq!(two.hi(), (vec![true], vec![]));
        }
        // The primary keys differ.
        let mut two = Two::new();
        two.esp_now([Some([1; 16]); 2]);
        two.radios[1].now_key([9; 16]).unwrap();
        assert_eq!(two.hi().1, [[0; 0]; 0]);
    }
}
