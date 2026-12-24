//! The router of the network a chip's station joins. It gives the chip an address by DHCP
//! (RFC 2131), and has no internet: its name server fails every question (RFC 1035) and it
//! answers what is sent outside with "network unreachable" (RFC 792).

use std::net::Ipv4Addr;

use smoltcp::iface::SocketHandle;
use smoltcp::socket::udp;
use smoltcp::time::Instant;
use smoltcp::wire::{DhcpMessageType, DhcpPacket, DhcpRepr, IpAddress, IpEndpoint};

use crate::beside;
use crate::link::Link;

/// The access point's address as `simf-esp32c3` tells it to the chip.
pub(crate) const MAC: [u8; 6] = [0x02, 0x53, 0x69, 0x6D, 0x46, 0x01];
/// The router's address, unless the user typed the chip's and it asks for none. A program's own access point is
/// often at 192.168.x.1; this is far from it.
const HERE: Ipv4Addr = Ipv4Addr::new(10, 83, 70, 1);
/// The address it lends.
const LENT: Ipv4Addr = Ipv4Addr::new(10, 83, 70, 2);
/// How long an address is lent, in seconds.
const LEASE: u32 = 86_400;

#[derive(Debug)]
pub(crate) struct Router {
    pub(crate) name: String,
    pub(crate) link: Link,
    here: Ipv4Addr,
    /// The chip's address: the one lent, or until it asks for one, the one typed.
    pub(crate) address: Option<Ipv4Addr>,
    /// Whether it has the one lent.
    pub(crate) lent: bool,
    pub(crate) since: Instant,
    dhcp: SocketHandle,
    dns: SocketHandle,
}

impl Router {
    pub(crate) fn new(name: String, chip: Option<Ipv4Addr>, now: Instant) -> Router {
        let here = chip.map_or(HERE, |a| beside(a, 1));
        let mut link = Link::new(MAC, now);
        link.set_address(Some(here));
        let mut server = |port: u16| {
            let packets = || {
                let metadata = vec![udp::PacketMetadata::EMPTY; 8];
                udp::PacketBuffer::new(metadata, vec![0; 8 * 1024])
            };
            let mut socket = udp::Socket::new(packets(), packets());
            socket.bind(port).expect("a port that is not 0");
            link.sockets.add(socket)
        };
        let (dhcp, dns) = (server(67), server(53));
        Router {
            name,
            link,
            here,
            address: chip,
            lent: false,
            since: now,
            dhcp,
            dns,
        }
    }

    /// Goes on to `now`: what to tell the user.
    pub(crate) fn poll(&mut self, now: Instant) -> Vec<String> {
        let mut said = Vec::new();
        for _ in 0..self.link.received().len() {
            let Some(frame) = self.link.received().pop_front() else {
                break;
            };
            match self.outside(&frame) {
                Some((to, answer)) => {
                    said.push(format!(
                        "the program asked for {to}, outside its network: SimF's network has \
                         no internet"
                    ));
                    if let Some(answer) = answer {
                        self.link.transmit(answer);
                    }
                }
                None => self.link.receive(frame),
            }
        }
        self.link.poll(now);
        let mut answers = Vec::new();
        let socket = self.link.sockets.get_mut::<udp::Socket>(self.dhcp);
        while let Ok((asked, _)) = socket.recv() {
            answers.push(asked.to_vec());
        }
        for asked in answers {
            self.lend(&asked);
        }
        let socket = self.link.sockets.get_mut::<udp::Socket>(self.dns);
        let mut questions = Vec::new();
        while let Ok((asked, from)) = socket.recv() {
            questions.push((asked.to_vec(), from.endpoint));
        }
        for (asked, from) in questions {
            if let Some((name, answer)) = no_such_answer(&asked) {
                said.push(format!(
                    "the program looked for {name}: SimF's network has no internet"
                ));
                // (Room for it was in the socket when it came.)
                let _ = socket.send_slice(&answer, from);
            }
        }
        self.link.poll(now);
        said
    }

    /// Answers a DHCP message (RFC 2131, section 4.3): there is one address to lend, never
    /// the one typed, which may be that of the chip's own access point.
    fn lend(&mut self, asked: &[u8]) {
        let Ok(asked) = DhcpPacket::new_checked(asked) else {
            return;
        };
        let Ok(asked) = DhcpRepr::parse(&asked) else {
            return;
        };
        if !matches!(
            asked.message_type,
            DhcpMessageType::Discover | DhcpMessageType::Request
        ) {
            return;
        }
        if !self.lent {
            self.address = None;
            if self.here != HERE {
                self.here = HERE;
                self.link.set_address(Some(HERE));
            }
        }
        let message_type = match asked.message_type {
            DhcpMessageType::Discover => DhcpMessageType::Offer,
            DhcpMessageType::Request => {
                // For another server (4.3.2).
                if asked.server_identifier.is_some_and(|s| s != self.here) {
                    return;
                }
                let wanted = asked.requested_ip.unwrap_or(asked.client_ip);
                if wanted == LENT {
                    DhcpMessageType::Ack
                } else {
                    DhcpMessageType::Nak
                }
            }
            _ => return,
        };
        let refused = message_type == DhcpMessageType::Nak;
        if message_type == DhcpMessageType::Ack {
            self.address = Some(LENT);
            self.lent = true;
        }
        let given = |address| (!refused).then_some(address);
        let answer = DhcpRepr {
            message_type,
            transaction_id: asked.transaction_id,
            secs: 0,
            client_hardware_address: asked.client_hardware_address,
            client_ip: Ipv4Addr::UNSPECIFIED,
            your_ip: given(LENT).unwrap_or(Ipv4Addr::UNSPECIFIED),
            server_ip: Ipv4Addr::UNSPECIFIED,
            router: given(self.here),
            subnet_mask: given(Ipv4Addr::new(255, 255, 255, 0)),
            relay_agent_ip: Ipv4Addr::UNSPECIFIED,
            broadcast: asked.broadcast,
            requested_ip: None,
            client_identifier: None,
            server_identifier: Some(self.here),
            parameter_request_list: None,
            dns_servers: given(self.here).map(|a| [a].into_iter().collect()),
            max_size: None,
            lease_duration: (!refused).then_some(LEASE),
            renew_duration: None,
            rebind_duration: None,
            additional_options: &[],
        };
        let mut bytes = vec![0; answer.buffer_len()];
        if answer
            .emit(&mut DhcpPacket::new_unchecked(&mut bytes[..]))
            .is_err()
        {
            return;
        }
        // To everyone: the chip has no address yet, or may not keep the one it has.
        let to = IpEndpoint::new(IpAddress::Ipv4(Ipv4Addr::BROADCAST), 68);
        let socket = self.link.sockets.get_mut::<udp::Socket>(self.dhcp);
        let _ = socket.send_slice(&bytes, to);
    }

    /// Of a frame for an address outside the network: the address, and the answer, a
    /// "network unreachable" (RFC 792: type 3, code 0, then the packet's header and its
    /// first 8 bytes). None for an ICMP message's or a later fragment (RFC 1122, 3.2.2).
    fn outside(&self, frame: &[u8]) -> Option<(Ipv4Addr, Option<Vec<u8>>)> {
        let (ethernet, ip) = frame.split_at_checked(14)?;
        if ethernet[..6] != MAC || ethernet[12..] != [8, 0] || ip.len() < 20 || ip[0] >> 4 != 4 {
            return None;
        }
        let address = |at: usize| Ipv4Addr::new(ip[at], ip[at + 1], ip[at + 2], ip[at + 3]);
        let (from, to) = (address(12), address(16));
        let near = to.octets()[..3] == self.here.octets()[..3];
        if near || to.is_broadcast() || to.is_multicast() || to.is_unspecified() {
            return None;
        }
        let head = usize::from(ip[0] & 15) * 4;
        let first = (u16::from(ip[6]) << 8 | u16::from(ip[7])) & 0x1fff == 0;
        if head < 20 || ip.len() < head || ip[9] == 1 || !first {
            return Some((to, None));
        }
        let quoted = &ip[..ip.len().min(head + 8)];
        let mut icmp = [&[3, 0, 0, 0, 0, 0, 0, 0][..], quoted].concat();
        let sum = checksum(&icmp).to_be_bytes();
        icmp[2..4].copy_from_slice(&sum);
        let length = (20 + icmp.len() as u16).to_be_bytes();
        let mut header = [&[0x45, 0][..], &length, &[0, 0, 0, 0, 64, 1, 0, 0]].concat();
        header.extend(self.here.octets());
        header.extend(from.octets());
        let sum = checksum(&header).to_be_bytes();
        header[10..12].copy_from_slice(&sum);
        let answer = [&ethernet[6..12], &MAC, &[8, 0], &header, &icmp].concat();
        Some((to, Some(answer)))
    }
}

/// The internet checksum (RFC 1071).
fn checksum(bytes: &[u8]) -> u16 {
    let words = bytes.chunks(2);
    let words = words.map(|w| u32::from(w[0]) << 8 | u32::from(*w.get(1).unwrap_or(&0)));
    let mut sum: u32 = words.sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Of a question to the name server (RFC 1035, section 4.1): the name it asks for, and the
/// answer "server failure" (RCODE 2) with the question.
fn no_such_answer(asked: &[u8]) -> Option<(String, Vec<u8>)> {
    let header = asked.get(..12)?;
    // A standard question (QR and OPCODE 0), one of them.
    if header[2] & 0xf8 != 0 || header[4..6] != [0, 1] {
        return None;
    }
    let (mut at, mut labels) = (12, Vec::new());
    loop {
        let n = usize::from(*asked.get(at)?);
        at += 1;
        if n == 0 {
            break;
        }
        // (Not a pointer: a first name has nothing to point to.)
        let label = asked.get(at..at + n).filter(|_| n < 64)?;
        labels.push(String::from_utf8_lossy(label).into_owned());
        at += n;
    }
    let question = asked.get(12..at + 4)?;
    // An answer (QR), recursion as asked and available (RA).
    let flags = [header[2] | 0x80, 0x80 | 2];
    let answer = [&header[..2], &flags, &[0, 1, 0, 0, 0, 0, 0, 0], question].concat();
    let name: String = labels
        .join(".")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    Some((name, answer))
}
