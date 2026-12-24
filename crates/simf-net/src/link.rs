//! A smoltcp interface on frames in memory, and the TCP connections made from it.

use std::collections::VecDeque;
use std::net::Ipv4Addr;

use smoltcp::iface::{Config, Interface, PollResult, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::{Duration, Instant};
use smoltcp::wire::{EthernetAddress, IpAddress, IpCidr};

use crate::State;

/// The longest Ethernet frame, without its check sequence.
const LONGEST: usize = 1514;
/// Each connection's buffer, each way.
const BUFFER: usize = 16 * 1024;
/// How long the chip may leave data unanswered before a connection is lost.
const SILENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct Wire {
    received: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
}

struct Received(Vec<u8>);

struct Sent<'a>(&'a mut Vec<Vec<u8>>);

impl RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Sent<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let result = f(&mut frame);
        self.0.push(frame);
        result
    }
}

impl Device for Wire {
    type RxToken<'a> = Received;
    type TxToken<'a> = Sent<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Received, Sent<'_>)> {
        let frame = self.received.pop_front()?;
        Some((Received(frame), Sent(&mut self.sent)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Sent<'_>> {
        Some(Sent(&mut self.sent))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ethernet;
        capabilities.max_transmission_unit = LONGEST;
        capabilities
    }
}

pub(crate) struct Link {
    wire: Wire,
    interface: Interface,
    pub(crate) sockets: SocketSet<'static>,
    /// Sockets nobody holds, until they have ended.
    closing: Vec<SocketHandle>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("addresses", &self.interface.ip_addrs())
            .finish_non_exhaustive()
    }
}

impl Link {
    pub(crate) fn new(mac: [u8; 6], now: Instant) -> Link {
        let mut wire = Wire::default();
        // (The seed is smoltcp's own fixed one: a run gives the same every time.)
        let config = Config::new(EthernetAddress(mac).into());
        Link {
            interface: Interface::new(config, &mut wire, now),
            wire,
            sockets: SocketSet::new(Vec::new()),
            closing: Vec::new(),
        }
    }

    /// Its address, in a network of 256.
    pub(crate) fn set_address(&mut self, address: Option<Ipv4Addr>) {
        self.set_network(address.map(|a| (a, 24)));
    }

    pub(crate) fn set_network(&mut self, network: Option<(Ipv4Addr, u8)>) {
        self.interface.update_ip_addrs(|addresses| {
            addresses.clear();
            if let Some((address, prefix)) = network {
                // (There is room for more than one.)
                let _ = addresses.push(IpCidr::new(address.into(), prefix));
            }
        });
    }

    pub(crate) fn receive(&mut self, frame: Vec<u8>) {
        self.wire.received.push_back(frame);
    }

    /// The frames received and not looked at yet.
    pub(crate) fn received(&mut self) -> &mut VecDeque<Vec<u8>> {
        &mut self.wire.received
    }

    /// Sends a frame made elsewhere.
    pub(crate) fn transmit(&mut self, frame: Vec<u8>) {
        self.wire.sent.push(frame);
    }

    pub(crate) fn take_sent(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.wire.sent)
    }

    pub(crate) fn poll(&mut self, now: Instant) {
        while self.interface.poll(now, &mut self.wire, &mut self.sockets)
            == PollResult::SocketStateChanged
        {}
        let sockets = &mut self.sockets;
        self.closing.retain(|&handle| {
            let open = sockets.get::<tcp::Socket>(handle).is_open();
            if !open {
                sockets.remove(handle);
            }
            open
        });
    }

    /// Asks for a connection from port `local`; `None` if it cannot be asked for (no
    /// address of its own).
    pub(crate) fn connect(&mut self, to: Ipv4Addr, port: u16, local: u16) -> Option<SocketHandle> {
        let buffer = || tcp::SocketBuffer::new(vec![0; BUFFER]);
        let mut socket = tcp::Socket::new(buffer(), buffer());
        socket.set_timeout(Some(SILENCE));
        // A page's bytes go as they come, without waiting for more.
        socket.set_nagle_enabled(false);
        socket.set_ack_delay(None);
        let to = (IpAddress::Ipv4(to), port);
        socket.connect(self.interface.context(), to, local).ok()?;
        Some(self.sockets.add(socket))
    }

    pub(crate) fn state(&self, handle: SocketHandle) -> State {
        let socket = self.sockets.get::<tcp::Socket>(handle);
        match socket.state() {
            tcp::State::SynSent | tcp::State::SynReceived => State::Connecting,
            _ if socket.can_recv() => State::Open,
            // The chip's side has ended.
            tcp::State::CloseWait
            | tcp::State::LastAck
            | tcp::State::Closing
            | tcp::State::TimeWait => State::Finished,
            tcp::State::Closed => State::Lost,
            _ => State::Open,
        }
    }

    pub(crate) fn send(&mut self, handle: SocketHandle, bytes: &[u8]) -> usize {
        let socket = self.sockets.get_mut::<tcp::Socket>(handle);
        if socket.can_send() {
            socket.send_slice(bytes).unwrap_or(0)
        } else {
            0
        }
    }

    pub(crate) fn take(&mut self, handle: SocketHandle, most: usize) -> Vec<u8> {
        let socket = self.sockets.get_mut::<tcp::Socket>(handle);
        let mut bytes = vec![0; most.min(socket.recv_queue())];
        let n = socket.recv_slice(&mut bytes).unwrap_or(0);
        bytes.truncate(n);
        bytes
    }

    pub(crate) fn finish(&mut self, handle: SocketHandle) {
        self.sockets.get_mut::<tcp::Socket>(handle).close();
    }

    /// Ends it, and forgets it once it has ended.
    pub(crate) fn close(&mut self, handle: SocketHandle) {
        let finished = self.state(handle) == State::Finished;
        let socket = self.sockets.get_mut::<tcp::Socket>(handle);
        if finished {
            socket.close()
        } else {
            socket.abort()
        }
        self.closing.push(handle);
    }
}
