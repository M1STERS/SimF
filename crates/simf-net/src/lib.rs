//! The network a chip's Wi-Fi meets in SimF. It exists only in memory: it opens no socket
//! of the computer, so the chip reaches nothing but what is here. It has no clock: the same
//! calls at the same times give the same.
//!
//! - To a chip's access point it is a device that joins ([`Network`] asks for an address by
//!   DHCP) and connects to the chip's TCP ports ([`Network::connect`]).
//! - To a chip that joins a network it is the router: DHCP, a name server that finds
//!   nothing, "network unreachable" for every address outside, and the same connections to
//!   the chip's ports.
//!
//! The one who runs the circuit gives it what the chip did ([`Network::hear`], of
//! [`simf_core::NetworkOutput`]) and gives the chip what it answers ([`Network::poll`], of
//! [`simf_core::NetworkInput`]). Times are the run's, in seconds.
//!
//! TCP, IPv4 and ARP are smoltcp's. A program under test often uses smoltcp too, so this
//! crate's tests check the frames against the RFCs' own layouts, by hand.

mod link;
mod router;

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

use simf_core::{NetworkInput, NetworkOutput, Side};
use smoltcp::iface::SocketHandle;
use smoltcp::socket::dhcpv4;
use smoltcp::time::{Duration, Instant};

use link::Link;
use router::Router;

/// The address of SimF's device on a chip's access point: made up, locally administered.
pub const DEVICE: [u8; 6] = [0x02, 0x53, 0x69, 0x6D, 0x46, 0x10];
/// The most connections at once.
pub const CONNECTIONS: usize = 16;
/// How long a port that refuses is tried again: a program with one socket refuses while it
/// closes the connection before.
const PATIENCE: Duration = Duration::from_secs(3);
/// Between two tries.
const AGAIN: Duration = Duration::from_millis(20);
/// The most a run says: a program may ask for no end of addresses.
const SAID: usize = 20;
/// How long it waits for an address before it says that none came.
const NO_ADDRESS: Duration = Duration::from_secs(5);

/// What the user sets.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The password of the chip's access point.
    pub password: Option<String>,
    /// The chip's address, for a program that neither gives addresses by DHCP nor asks for
    /// one: its access point's, if it has one. A chip that asks for an address is lent one.
    pub address: Option<Ipv4Addr>,
    /// The name and, if it has one, the password of the network a chip that joins one
    /// finds. Without this, whatever name the program looks for, with any password.
    pub around: Option<(String, Option<String>)>,
}

/// Says whether there are passwords, not which.
impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("password", &self.password.as_ref().map(|_| "(not shown)"))
            .field("address", &self.address)
            .field("around", &self.around.as_ref().map(|(name, _)| name))
            .finish()
    }
}

/// How SimF's device stands with the chip's access point.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Joining {
    /// It asked, and waits for the answer.
    #[default]
    Asked,
    /// The access point has a password, and the user gave none.
    NeedsPassword,
    /// The access point refused it: why.
    Refused(String),
    /// It is on the network.
    Joined,
}

/// What the network is like now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// The chip's access point, if it is up: its name, and how SimF's device stands with it.
    pub access_point: Option<(String, Joining)>,
    /// The name of the network the chip's station is on.
    pub station: Option<String>,
    /// The address the chip is reached at, once known.
    pub address: Option<Ipv4Addr>,
}

/// A connection to a port of the chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Connection(u64);

/// How a connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Being made.
    Connecting,
    /// Made.
    Open,
    /// The chip has sent all it will, and all of it was taken.
    Finished,
    /// The chip has nothing at that port.
    Refused,
    /// It ended before its time: the chip reset it, left the network or stopped answering.
    Lost,
}

#[derive(Debug)]
struct Client {
    side: Side,
    to: Ipv4Addr,
    port: u16,
    /// `None` between two tries.
    socket: Option<SocketHandle>,
    since: Instant,
    again: Instant,
    /// Once made or given up; what became of it.
    made: bool,
    over: Option<State>,
}

/// SimF's device on the chip's access point.
#[derive(Debug)]
struct Device {
    name: String,
    protected: bool,
    joining: Joining,
    /// Once it has joined.
    link: Option<Link>,
    dhcp: Option<SocketHandle>,
    address: Option<Ipv4Addr>,
    since: Instant,
}

/// The network: see the crate's documentation.
#[derive(Debug)]
pub struct Network {
    settings: Settings,
    now: Instant,
    device: Option<Device>,
    router: Option<Router>,
    clients: BTreeMap<Connection, Client>,
    next: u64,
    /// The last port a connection left from.
    local: u16,
    out: Vec<NetworkInput>,
    notices: Vec<String>,
    said: BTreeSet<String>,
}

fn instant(seconds: f64) -> Instant {
    Instant::from_micros((seconds * 1e6) as i64)
}

/// Another address of the network (/24) `address` is in, for SimF's side.
fn beside(address: Ipv4Addr, wanted: u8) -> Ipv4Addr {
    let [a, b, c, d] = address.octets();
    let mine = if d == wanted { wanted + 1 } else { wanted };
    Ipv4Addr::new(a, b, c, mine)
}

impl Network {
    /// A network with `settings`, at the start of a run.
    pub fn new(settings: Settings) -> Network {
        let mut network = Network {
            settings: Settings::default(),
            now: Instant::ZERO,
            device: None,
            router: None,
            clients: BTreeMap::new(),
            next: 0,
            local: 0,
            out: Vec::new(),
            notices: Vec::new(),
            said: BTreeSet::new(),
        };
        network.set(settings);
        network
    }

    /// Changes what the user set; the chip's access point is asked again if it matters. A
    /// network the chip has joined, it stays on: the one around it is the next it joins.
    pub fn set(&mut self, settings: Settings) {
        if settings == self.settings {
            return;
        }
        let address = settings.address != self.settings.address;
        if settings.around != self.settings.around {
            let (name, password) = settings.around.clone().unzip();
            let password = password.flatten();
            self.out.push(NetworkInput::Around { name, password });
        }
        self.settings = settings;
        if let Some(device) = &self.device
            && (address || device.joining != Joining::Joined)
        {
            let (name, protected) = (device.name.clone(), device.protected);
            if device.joining == Joining::Joined {
                self.out.push(NetworkInput::Leave { mac: DEVICE });
            }
            self.lose(Side::AccessPoint);
            self.join(name, protected);
        }
        // (A chip that has an address of the router's keeps it.)
        if address
            && let Some(router) = &self.router
            && !router.lent
        {
            let name = router.name.clone();
            self.lose(Side::Station);
            self.router = Some(Router::new(name, self.settings.address, self.now));
        }
    }

    /// The chip did `what`.
    pub fn hear(&mut self, what: NetworkOutput) {
        match what {
            NetworkOutput::AccessPoint { name, password } => {
                self.lose(Side::AccessPoint);
                self.join(name, password);
            }
            NetworkOutput::AccessPointStopped => {
                self.lose(Side::AccessPoint);
                self.device = None;
            }
            NetworkOutput::Joined { mac } if mac == DEVICE => self.joined(),
            NetworkOutput::Refused { mac, why } if mac == DEVICE => {
                if let Some(device) = &mut self.device {
                    device.joining = Joining::Refused(why);
                }
            }
            // (What the chip sends to other radios is not for this network.)
            NetworkOutput::Joined { .. }
            | NetworkOutput::Refused { .. }
            | NetworkOutput::Air(_) => {}
            NetworkOutput::Connected { name } => {
                self.lose(Side::Station);
                self.router = Some(Router::new(name, self.settings.address, self.now));
            }
            NetworkOutput::Disconnected => {
                self.lose(Side::Station);
                self.router = None;
            }
            NetworkOutput::Frame { side, bytes } => {
                if let Some(link) = self.link(side) {
                    link.receive(bytes);
                }
            }
        }
    }

    fn link(&mut self, side: Side) -> Option<&mut Link> {
        match side {
            Side::AccessPoint => self.device.as_mut()?.link.as_mut(),
            Side::Station => Some(&mut self.router.as_mut()?.link),
        }
    }

    /// The connections on `side` are lost.
    fn lose(&mut self, side: Side) {
        for client in self.clients.values_mut().filter(|c| c.side == side) {
            client.socket = None;
            client.over.get_or_insert(State::Lost);
        }
    }

    /// SimF's device asks to join the chip's access point.
    fn join(&mut self, name: String, protected: bool) {
        let password = self.settings.password.clone().filter(|_| protected);
        let joining = if protected && password.is_none() {
            Joining::NeedsPassword
        } else {
            let mac = DEVICE;
            self.out.push(NetworkInput::Join { mac, password });
            Joining::Asked
        };
        self.device = Some(Device {
            name,
            protected,
            joining,
            link: None,
            dhcp: None,
            address: None,
            since: self.now,
        });
    }

    fn joined(&mut self) {
        let Some(device) = &mut self.device else {
            return;
        };
        device.joining = Joining::Joined;
        device.since = self.now;
        let mut link = Link::new(DEVICE, self.now);
        if let Some(address) = self.settings.address {
            link.set_address(Some(beside(address, 200)));
            device.address = Some(address);
        } else {
            let mut dhcp = dhcpv4::Socket::new();
            // A program's DHCP server may start after its access point.
            let mut retry = dhcp.get_retry_config();
            retry.discover_timeout = Duration::from_millis(500);
            retry.initial_request_timeout = Duration::from_millis(500);
            dhcp.set_retry_config(retry);
            device.dhcp = Some(link.sockets.add(dhcp));
        }
        device.link = Some(link);
    }

    /// Goes on to `now`: what the network does to the chip then.
    pub fn poll(&mut self, now: f64) -> Vec<NetworkInput> {
        self.now = self.now.max(instant(now));
        for side in [Side::AccessPoint, Side::Station] {
            self.poll_side(side);
        }
        self.poll_clients();
        // What the connections just asked for leaves at once.
        for side in [Side::AccessPoint, Side::Station] {
            self.poll_side(side);
        }
        std::mem::take(&mut self.out)
    }

    fn poll_side(&mut self, side: Side) {
        let now = self.now;
        match side {
            Side::AccessPoint => {
                let Some(device) = &mut self.device else {
                    return;
                };
                let Some(link) = &mut device.link else {
                    return;
                };
                link.poll(now);
                if let Some(dhcp) = device.dhcp {
                    match link.sockets.get_mut::<dhcpv4::Socket>(dhcp).poll() {
                        Some(dhcpv4::Event::Configured(config)) => {
                            let address = config.server.address;
                            let mine = config.address;
                            link.set_network(Some((mine.address(), mine.prefix_len())));
                            device.address = Some(address);
                        }
                        Some(dhcpv4::Event::Deconfigured) => {
                            link.set_address(None);
                            device.address = None;
                        }
                        None => {}
                    }
                }
                let late = device.address.is_none() && now >= device.since + NO_ADDRESS;
                if late {
                    self.say(
                        "the program's access point gives no address (it has no DHCP server): \
                         type the chip's address to open its page",
                    );
                }
            }
            Side::Station => {
                let Some(router) = &mut self.router else {
                    return;
                };
                let said = router.poll(now);
                let late = router.address.is_none() && now >= router.since + NO_ADDRESS;
                for words in said {
                    self.say(&words);
                }
                if late {
                    self.say(
                        "the program has joined the network and asks for no address by DHCP: \
                         type the chip's address to open its page",
                    );
                }
            }
        }
        if let Some(link) = self.link(side) {
            let frames = link.take_sent();
            let frames = frames.into_iter();
            self.out
                .extend(frames.map(|bytes| NetworkInput::Frame { side, bytes }));
        }
    }

    /// Says `words`, once a run.
    fn say(&mut self, words: &str) {
        if self.said.len() < SAID && self.said.insert(words.to_string()) {
            self.notices.push(words.to_string());
        }
    }

    /// What the user should know, since the last call.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// What it is like now.
    pub fn status(&self) -> Status {
        let device = self.device.as_ref();
        let router = self.router.as_ref();
        Status {
            access_point: device.map(|d| (d.name.clone(), d.joining.clone())),
            station: router.map(|r| r.name.clone()),
            address: self.reached().map(|(_, address)| address),
        }
    }

    /// The side and the address the chip is reached at: its access point first.
    fn reached(&self) -> Option<(Side, Ipv4Addr)> {
        let device = self.device.as_ref().and_then(|d| d.address);
        // The address typed is the access point's, if the chip has one.
        let router = self.router.as_ref();
        let router = router.filter(|r| r.lent || self.device.is_none());
        let router = router.and_then(|r| r.address);
        let device = device.map(|a| (Side::AccessPoint, a));
        device.or(router.map(|a| (Side::Station, a)))
    }

    /// Connects to `port` of the chip, or says why it cannot.
    pub fn connect(&mut self, port: u16) -> Result<Connection, &'static str> {
        let Some((side, to)) = self.reached() else {
            return Err("the chip is on no network yet");
        };
        if self.clients.len() >= CONNECTIONS {
            return Err("too many connections");
        }
        let connection = Connection(self.next);
        self.next += 1;
        let client = Client {
            side,
            to,
            port,
            socket: None,
            since: self.now,
            again: self.now,
            made: false,
            over: None,
        };
        self.clients.insert(connection, client);
        Ok(connection)
    }

    fn poll_clients(&mut self) {
        let now = self.now;
        let mut clients = std::mem::take(&mut self.clients);
        for client in clients.values_mut().filter(|c| c.over.is_none()) {
            let mut local = self.local;
            let Some(link) = self.link(client.side) else {
                client.over = Some(State::Lost);
                continue;
            };
            match client.socket {
                None if now >= client.again => {
                    // From the ports for such uses (RFC 6335, section 6).
                    local = if local < 49152 {
                        49152
                    } else {
                        local.wrapping_add(1).max(49152)
                    };
                    client.socket = link.connect(client.to, client.port, local);
                }
                None => {}
                Some(socket) => {
                    let state = link.state(socket);
                    client.made |= state == State::Open || state == State::Finished;
                    // A connection being made is reset: nothing listens there now.
                    if state == State::Lost && !client.made {
                        link.sockets.remove(socket);
                        client.socket = None;
                        client.again = now + AGAIN;
                        if now >= client.since + PATIENCE {
                            client.over = Some(State::Refused);
                        }
                    }
                }
            }
            self.local = local;
        }
        self.clients = clients;
    }

    /// How `connection` is.
    pub fn state(&mut self, connection: Connection) -> State {
        let Some(client) = self.clients.get(&connection) else {
            return State::Lost;
        };
        if let Some(over) = client.over {
            return over;
        }
        let (side, socket, made) = (client.side, client.socket, client.made);
        match (socket, self.link(side)) {
            (Some(socket), Some(link)) => match link.state(socket) {
                State::Lost if !made => State::Connecting,
                state => state,
            },
            _ => State::Connecting,
        }
    }

    fn socket(&mut self, connection: Connection) -> Option<(&mut Link, SocketHandle)> {
        let client = self.clients.get(&connection)?;
        let (side, socket) = (client.side, client.socket?);
        Some((self.link(side)?, socket))
    }

    /// Sends as much of `bytes` as fits now: how many.
    pub fn send(&mut self, connection: Connection, bytes: &[u8]) -> usize {
        self.socket(connection)
            .map_or(0, |(link, socket)| link.send(socket, bytes))
    }

    /// What came from the chip, at most `most` bytes.
    pub fn receive(&mut self, connection: Connection, most: usize) -> Vec<u8> {
        self.socket(connection)
            .map_or_else(Vec::new, |(link, socket)| link.take(socket, most))
    }

    /// Says that nothing more will be sent; what comes is still taken.
    pub fn finish(&mut self, connection: Connection) {
        if let Some((link, socket)) = self.socket(connection) {
            link.finish(socket);
        }
    }

    /// Ends `connection` and forgets it: a clean end if the chip has ended its side, a
    /// reset otherwise.
    pub fn close(&mut self, connection: Connection) {
        if let Some((link, socket)) = self.socket(connection) {
            link.close(socket);
        }
        self.clients.remove(&connection);
    }

    /// Whether something may happen soon: a connection is made or being made.
    pub fn is_busy(&self) -> bool {
        self.clients.values().any(|c| c.over.is_none())
    }
}
