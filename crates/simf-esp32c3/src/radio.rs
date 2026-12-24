//! The Wi-Fi radio's state, as the driver's functions and the network outside see it. It
//! knows nothing of the program's memory: [`crate::driver`] reads the calls' arguments
//! and hands the program what waits here.
//!
//! What it does follows ESP-IDF v5.5.1's Wi-Fi guide (docs/en/api-guides/wifi.rst, "the
//! guide" below) and the header of the driver. The guide gives no times: those below are
//! SimF's assumptions.
//!
//! Its state at a time depends only on the calls and the inputs up to it, whenever
//! [`Radio::settle`] is called, so that a run in other pieces gives the same.

use std::collections::VecDeque;

use simf_core::{NetworkInput, NetworkOutput, Side};
use simf_mcu::Ticks;

use crate::chip::TICK_HZ;

const US: Ticks = TICK_HZ / 1_000_000;
/// A frame's time on the air, whatever its length (assumed).
const FRAME: Ticks = 200 * US;
/// From a call to connect to its result (assumed).
const CONNECT: Ticks = 50_000 * US;
/// A scan (assumed).
const SCAN: Ticks = 100_000 * US;
/// From a call to its event, where the driver answers at once (assumed).
const SOON: Ticks = 100 * US;
/// Frames waiting to leave, and frames received that the driver has not handed over: at
/// most this many, the driver's default number of dynamic buffers each way (the header's
/// CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM and ..._RX_BUFFER_NUM).
const BUFFERS: usize = 32;
/// The devices an ESP32-C3's access point takes (the header's ESP_WIFI_MAX_CONN_NUM).
const DEVICES: usize = 10;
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
}

/// wifi_auth_mode_t's values SimF uses.
pub(crate) const AUTH_OPEN: u32 = 0;
const AUTH_WEP: u32 = 1;
const AUTH_WPA2_PSK: u32 = 3;
/// The strongest mode a personal access point takes, WPA2/WPA3 mixed.
const AUTH_WPA2_WPA3_PSK: u32 = 7;

/// wifi_err_reason_t's values SimF gives (the guide's "Wi-Fi Reason Code").
const REASON_ASSOC_LEAVE: u8 = 8;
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
}

/// The driver's events (wifi_event_t) SimF posts, with what each says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    ScanDone { found: u8 },
    StationStart,
    StationStop,
    StationConnected(Found),
    StationDisconnected { ssid: Vec<u8>, reason: u8 },
    ApStart,
    ApStop,
    ApJoined { mac: [u8; 6], aid: u8 },
    ApLeft { mac: [u8; 6], aid: u8, reason: u8 },
    ApWrongPassword { mac: [u8; 6] },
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
}

/// What the radio does later by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Timed {
    /// The end of a connection attempt.
    Connect,
    ScanDone,
    Sent(Side),
    Event(Event),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Link {
    #[default]
    Off,
    Connecting,
    /// On this network, whatever the settings say since.
    Connected(Found),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Radio {
    /// The network a station finds, kept across resets.
    pub(crate) network: Option<Network>,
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
    /// The devices on the access point, by their association number, from 1.
    devices: [Option<[u8; 6]>; DEVICES],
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
fn left(ssid: Vec<u8>) -> Event {
    Event::StationDisconnected {
        ssid,
        reason: REASON_ASSOC_LEAVE,
    }
}

fn text(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

impl Radio {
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
            Timed::Connect => Ready::Event(self.connected(at)),
            Timed::ScanDone => {
                self.state.scanning = false;
                self.state.found = self.scan().into_iter().collect();
                let found = self.state.found.len() as u8;
                Ready::Event(Event::ScanDone { found })
            }
            Timed::Sent(side) => Ready::Sent(side, true),
            Timed::Event(event) => Ready::Event(event),
        };
        self.state.ready.push_back(ready);
    }

    /// The access points a scan finds.
    fn scan(&self) -> Option<Found> {
        let wanted = self.state.scan_for.as_ref();
        let found = match &self.network {
            Some(network) => Found {
                ssid: network.name.clone().into_bytes(),
                authmode: match network.password {
                    Some(_) => AUTH_WPA2_PSK,
                    None => AUTH_OPEN,
                },
            },
            None => self.any(wanted),
        };
        wanted.is_none_or(|w| *w == found.ssid).then_some(found)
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
        Found { ssid, authmode }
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
                    Ok(Found {
                        ssid: config.ssid.clone(),
                        authmode: security,
                    })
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
                    ssid: config.ssid,
                    reason,
                }
            }
        }
    }

    fn given(&mut self, at: Ticks, input: NetworkInput) {
        match input {
            NetworkInput::Join { mac, password } => match self.join(mac, password.as_deref()) {
                Ok(aid) => {
                    self.state
                        .ready
                        .push_back(Ready::Event(Event::ApJoined { mac, aid }));
                    self.tell(at, NetworkOutput::Joined { mac });
                }
                Err(why) => self.tell(at, NetworkOutput::Refused { mac, why }),
            },
            NetworkInput::Around { name, password } => {
                self.network = name.map(|name| Network { name, password });
            }
            NetworkInput::Leave { mac } => {
                if let Some(k) = self.state.device(mac) {
                    self.state.devices[k] = None;
                    self.state.ready.push_back(Ready::Event(Event::ApLeft {
                        mac,
                        aid: k as u8 + 1,
                        reason: REASON_ASSOC_LEAVE,
                    }));
                }
            }
            NetworkInput::Frame { side, bytes } => {
                let s = &mut self.state;
                // From a device not on the access point, or with the station on no
                // network, the driver hands over nothing.
                let from: Option<[u8; 6]> = bytes.get(6..12).and_then(|b| b.try_into().ok());
                let on = match side {
                    Side::Station => matches!(s.link, Link::Connected(_)),
                    Side::AccessPoint => from.is_some_and(|mac| s.device(mac).is_some()),
                };
                let waiting = s.ready.iter().filter(|r| matches!(r, Ready::Frame(..)));
                if on && fits(bytes.len()) && waiting.count() < BUFFERS {
                    s.ready.push_back(Ready::Frame(side, bytes));
                }
            }
        }
    }

    /// A device joins the access point: its association number, or why not.
    fn join(&mut self, mac: [u8; 6], password: Option<&str>) -> Result<u8, String> {
        let s = &mut self.state;
        if !s.ap_up {
            return Err("the access point is off".into());
        }
        if s.ap.authmode != AUTH_OPEN {
            let Some(password) = password else {
                return Err("it needs a password".into());
            };
            if password.as_bytes() != s.ap.password {
                s.ready
                    .push_back(Ready::Event(Event::ApWrongPassword { mac }));
                return Err("the password is wrong".into());
            }
        }
        if let Some(k) = s.device(mac) {
            return Ok(k as u8 + 1);
        }
        let most = usize::from(s.ap.max_connection).min(DEVICES);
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
        if let Link::Connected(_) = self.state.link {
            self.tell(now, NetworkOutput::Disconnected);
        }
        if self.state.ap_up {
            self.tell(now, NetworkOutput::AccessPointStopped);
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
            self.state.ap.max_connection = DEVICES as u8;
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
                    events.push(left(network.ssid));
                    self.tell(now, NetworkOutput::Disconnected);
                }
                events.push(Event::StationStop);
            }
        }
        let up = wanted(&self.state, ACCESS_POINT);
        if up != std::mem::replace(&mut self.state.ap_up, up) {
            if up {
                events.push(Event::ApStart);
                self.announce(now);
            } else {
                self.drop_frames(now, Side::AccessPoint);
                events.extend(self.state.waiting(Side::AccessPoint));
                self.state.devices = Default::default();
                events.push(Event::ApStop);
                self.tell(now, NetworkOutput::AccessPointStopped);
            }
        }
        events
    }

    fn announce(&mut self, now: Ticks) {
        let ap = &self.state.ap;
        let what = NetworkOutput::AccessPoint {
            name: text(&ap.ssid),
            password: ap.authmode != AUTH_OPEN,
        };
        self.tell(now, what);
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

    pub(crate) fn set_station(&mut self, mut config: StationConfig) -> Call {
        self.state.check(false)?;
        if self.state.mode & STATION == 0 {
            return Err(err::MODE);
        }
        if self.state.link == Link::Connecting {
            return Err(err::STATE);
        }
        // The header's wifi_scan_threshold_t: "In case this value is not set and password
        // is set as per WPA2 standards(password len >= 8), it will be defaulted to WPA2".
        if config.threshold == AUTH_OPEN && config.password.len() >= 8 {
            config.threshold = AUTH_WPA2_PSK;
        }
        self.state.station = config;
        Ok(())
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
        let changed = config != self.state.ap;
        self.state.ap = config;
        if changed && self.state.ap_up {
            self.announce(now);
        }
        Ok(())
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
        let ssid = match self.state.leave() {
            Link::Off => return Ok(()),
            Link::Connecting => self.state.station.ssid.clone(),
            Link::Connected(network) => {
                self.tell(now, NetworkOutput::Disconnected);
                network.ssid
            }
        };
        self.drop_frames(now, Side::Station);
        self.state.later(now + SOON, Timed::Event(left(ssid)));
        Ok(())
    }

    pub(crate) fn start_scan(&mut self, now: Ticks, name: Option<Vec<u8>>) -> Call {
        self.state.check(true)?;
        if !self.state.station_up {
            return Err(err::MODE);
        }
        if self.state.link == Link::Connecting {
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
        if self.state.link == Link::Connecting {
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
        self.tell(at, NetworkOutput::Frame { side, bytes });
    }
}

/// Whether a frame is as long as an Ethernet frame may be, from its header alone.
fn fits(len: usize) -> bool {
    (14..=LONGEST).contains(&len)
}

/// The header's numbers used here, with its names: `driver`'s tests compare them.
#[cfg(test)]
pub(crate) const NUMBERS: [(u32, &str); 14] = [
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
    (DEVICES as u32, "ESP_WIFI_MAX_CONN_NUM"),
    (BUFFERS as u32, "CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM"),
    (BUFFERS as u32, "CONFIG_ESP_WIFI_DYNAMIC_RX_BUFFER_NUM"),
];
